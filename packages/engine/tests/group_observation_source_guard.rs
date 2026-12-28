use std::path::{Path, PathBuf};

const LEGACY_EXPRESSIONS: [&str; 5] = [
    "minute_closes.clone()",
    "daily_bars.clone()",
    "observation_overrides.clone()",
    "stocks.clone()",
    "stock.clone()",
];

fn handle_start_body(source: &str) -> syn::Block {
    let file = syn::parse_file(source).expect("解析 GroupState 源码");
    for item in file.items {
        match item {
            syn::Item::Impl(implementation) => {
                for member in implementation.items {
                    if let syn::ImplItem::Fn(method) = member {
                        if method.sig.ident == "handle_start" {
                            return method.block;
                        }
                    }
                }
            }
            syn::Item::Fn(function) if function.sig.ident == "handle_start" => {
                return *function.block;
            }
            _ => {}
        }
    }
    panic!("handle_start 不存在");
}

fn assert_no_owned_clones(body: syn::Block) {
    use syn::visit::Visit;
    struct Guard;
    impl<'ast> Visit<'ast> for Guard {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            if call.method == "clone" {
                let receiver = match call.receiver.as_ref() {
                    syn::Expr::Field(field) => match &field.member {
                        syn::Member::Named(name) => Some(name),
                        _ => None,
                    },
                    syn::Expr::Path(path) => path.path.get_ident(),
                    _ => None,
                };
                if let Some(name) = receiver {
                    let expression = format!("{name}.clone()");
                    assert!(
                        !LEGACY_EXPRESSIONS.contains(&expression.as_str()),
                        "handle_start 不得含旧表达式 {expression}"
                    );
                }
            }
            syn::visit::visit_expr_method_call(self, call);
        }
    }
    Guard.visit_block(&body);
}

fn source_path() -> Option<PathBuf> {
    std::env::var_os("GROUP_OBSERVATION_SOURCE").map(|path| {
        let path = PathBuf::from(path);
        if path.is_absolute() {
            path
        } else {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(path)
        }
    })
}

#[test]
fn handle_start_uses_borrowed_observation_inputs() {
    let override_source;
    let source = if let Some(path) = source_path() {
        override_source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("读取观察源文件 {} 失败：{error}", path.display()));
        override_source.as_str()
    } else {
        include_str!("../src/runtime/group.rs")
    };
    let body = handle_start_body(source);
    assert_no_owned_clones(body);
    for allowed in [
        "self.observation_overrides.get(&(stock_idx as u16)).cloned()",
        "Arc::clone(&snapshot.stocks)",
        "snapshot.stocks.iter().cloned()",
    ] {
        assert_no_owned_clones(handle_start_body(&format!(
            "fn handle_start() {{ {allowed}; }}"
        )));
        assert!(
            !LEGACY_EXPRESSIONS
                .iter()
                .any(|legacy| allowed.contains(legacy)),
            "Arc/iterator 借用正控不得命中守卫：{allowed}"
        );
    }
}

#[test]
fn legacy_owned_clone_negative_control_is_rejected() {
    let body = "fn handle_start() { inputs.minutes = stock.minute_closes.clone(); }";
    let rejected = LEGACY_EXPRESSIONS
        .iter()
        .any(|legacy| body.contains(legacy));
    assert!(rejected, "legacy 负控必须命中守卫");
    assert_no_owned_clones(handle_start_body(
        "fn handle_start() { let minutes = Arc::clone(overrides.get(&0).unwrap()); }",
    ));
    assert!(std::panic::catch_unwind(|| assert_no_owned_clones(handle_start_body(body))).is_err());
}

#[test]
fn comments_do_not_end_the_method_or_count_as_clones() {
    let source = "impl GroupState {    fn handle_start() { /* stock.clone() } */ let _ = 1; } }";
    assert_no_owned_clones(handle_start_body(source));
}

#[test]
#[should_panic(expected = "旧表达式")]
fn multiline_owned_clone_is_rejected() {
    assert_no_owned_clones(handle_start_body(
        "impl GroupState {    fn handle_start() { stock
        .clone(); } }",
    ));
}
