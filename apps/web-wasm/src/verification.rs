use super::*;

// ---------------------------------------------------------------------------
// 验证专用入口（feature = verification-harness；正式产物零暴露）。
//
// 正式产品通过 `World` 的组/交易部构造调用 `WorkerHandle::spawn_ready`；
// 验证入口另行导出，便于在 `verification-harness` 下保持请求者链路存活并做
// 双 Worker 闭环。构建这些验证入口时须显式启用 `verification-harness` feature；
// 正式产物不包含它们。
// ---------------------------------------------------------------------------

/// 验证：保持旧入口可重复 spawn/join 的常量闭包合同。
#[wasm_bindgen]
pub fn verification_facade_spawn(ack_timeout_ms: u32) -> Result<u32, JsValue> {
    let handle = libos::thread_facade::Builder::new()
        .name("verification-spawn".to_owned())
        .spawn(|| 0x5A5Au32)
        .map_err(|error| JsValue::from_str(&format!("verification_facade_spawn 失败：{error}")))?;
    // JoinHandle 必须存活到 join；返回 join 槽索引供宿主侧 join。
    let index = u32::MAX; // R+C 句柄没有 arena 槽号。
    FACADE_VERIFY_HANDLES.with(|slot| {
        let mut store = slot.borrow_mut();
        if store.is_some() {
            return Err(JsValue::from_str(
                "verification_facade_spawn：已有在途句柄（验证入口一次只允许一个）",
            ));
        }
        *store = Some(handle);
        let _ = ack_timeout_ms; // 预留：门面当前固定 SPAWN_ACK_TIMEOUT_MS
        Ok(index)
    })
}

/// 验证 release WASM 的真实 panic 与 hard trap；正式产物不暴露此入口。
#[wasm_bindgen]
pub fn verification_facade_spawn_death(mode: u32) -> Result<u32, JsValue> {
    if mode > 2 {
        return Err(JsValue::from_str("未知 death fixture"));
    }
    FACADE_VERIFY_HANDLES.with(|slot| {
        if slot.borrow().is_some() {
            return Err(JsValue::from_str("verification death：已有在途句柄"));
        }
        Ok(())
    })?;
    libos::thread_facade::verification_spawn_detached_death(mode)
        .map_err(|error| JsValue::from_str(&error))?;
    FACADE_VERIFY_DEATH.with(|slot| *slot.borrow_mut() = Some(mode));
    Ok(u32::MAX) // R+C 句柄没有 arena 槽号。
}

/// 验证：发起一次槽协议 spawn（请求者侧 H1-H5），返回 join 句柄索引。
/// 闭包忠实执行一次并返回常量，用于验证 W1-W3 与 join 取回。
#[wasm_bindgen]
pub fn verification_facade_spawn_probed(ack_timeout_ms: u32) -> Result<u32, JsValue> {
    verification_begin_probe()?;
    verification_capture_probe(0);
    let handle = libos::thread_facade::Builder::new()
        .name("verification-spawn".to_owned())
        .spawn(|| {
            verification_capture_probe(1);
            0x5A5Au32
        })
        .map_err(|error| JsValue::from_str(&format!("verification_facade_spawn 失败：{error}")))?;
    // JoinHandle 必须存活到 join；返回 join 槽索引供宿主侧 join。
    let index = u32::MAX; // R+C 句柄没有 arena 槽号。
    FACADE_VERIFY_HANDLES.with(|slot| {
        let mut store = slot.borrow_mut();
        if store.is_some() {
            return Err(JsValue::from_str(
                "verification_facade_spawn：已有在途句柄（验证入口一次只允许一个）",
            ));
        }
        *store = Some(handle);
        let _ = ack_timeout_ms; // 预留：门面当前固定 SPAWN_ACK_TIMEOUT_MS
        Ok(index)
    })
}

/// 验证：外层 child 同步 spawn/join grandchild；主线程必须独立接收嵌套 H5。
#[wasm_bindgen]
pub fn verification_facade_spawn_nested() -> Result<u32, JsValue> {
    verification_begin_probe()?;
    verification_capture_probe(0);
    let handle = libos::thread_facade::Builder::new()
        .name("verification-outer".to_owned())
        .spawn(|| {
            verification_capture_probe(1);
            libos::thread_facade::Builder::new()
                .name("verification-inner".to_owned())
                .spawn(|| {
                    verification_capture_probe(2);
                    0x5A5Au32
                })
                .expect("verification nested spawn 失败")
                .join()
                .expect("verification nested join 失败")
        })
        .map_err(|error| JsValue::from_str(&format!("verification nested spawn 失败：{error}")))?;
    let index = u32::MAX; // R+C 句柄没有 arena 槽号。
    FACADE_VERIFY_HANDLES.with(|slot| {
        let mut store = slot.borrow_mut();
        if store.is_some() {
            return Err(JsValue::from_str("verification nested spawn：已有在途句柄"));
        }
        *store = Some(handle);
        Ok(index)
    })
}

// 固定三个角色记录，仅供验证读取；不形成运行时调度/业务状态或新生产 import。
static FACADE_VERIFY_PROBES: [AtomicU32; 15] = [const { AtomicU32::new(0) }; 15];

static FACADE_VERIFY_PROBE_STARTED: AtomicU32 = AtomicU32::new(0);

fn verification_begin_probe() -> Result<(), JsValue> {
    FACADE_VERIFY_PROBE_STARTED
        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
        .map(|_| ())
        .map_err(|_| JsValue::from_str("verification probe 每实例只允许一轮；请创建独立实例"))
}

thread_local! {
    static FACADE_VERIFY_TLS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn verification_capture_probe(index: usize) {
    assert!(
        index < 3,
        "verification probe 超出 engine/child/grandchild 范围"
    );
    let marker = 0x5A5Au32;
    let stack_addr = &marker as *const u32 as u32;
    let now = libos::clock::Instant::now();
    let monotonic = libos::clock::Instant::now() >= now;
    FACADE_VERIFY_TLS.with(|cell| {
        let previous = cell.replace(marker);
        for (offset, value) in [
            stack_addr,
            cell as *const _ as u32,
            previous,
            marker,
            u32::from(monotonic),
        ]
        .into_iter()
        .enumerate()
        {
            FACADE_VERIFY_PROBES[index * 5 + offset].store(value, Ordering::Release);
        }
    });
}

/// 验证：读取 engine/child/grandchild 的 stack/TLS 地址、TLS 前后值与 clock 单调标记。
#[wasm_bindgen]
pub fn verification_facade_probe() -> Result<JsValue, JsValue> {
    let probes: Vec<u32> = FACADE_VERIFY_PROBES
        .iter()
        .map(|value| value.load(Ordering::Acquire))
        .collect();
    to_js(&probes)
}

/// 验证：join 上一次 verification_facade_spawn 并返回 u32 结果。
#[wasm_bindgen]
pub fn verification_facade_join() -> Result<u32, JsValue> {
    if let Some(_mode) = FACADE_VERIFY_DEATH.with(|slot| slot.borrow_mut().take()) {
        let deadline = libos::clock::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Some((code, _, _)) = libos::thread_facade::verification_pool_fault() {
                let kind = if code == 4 { "HARDTRAP" } else { "PANIC" };
                return Err(JsValue::from_str(&format!("FACADE_DEAD_{kind}:0x{code:X}")));
            }
            if libos::clock::Instant::now() >= deadline {
                return Err(JsValue::from_str("verification death 等待池故障超时"));
            }
            libos::thread_facade::sleep_current(std::time::Duration::from_millis(1));
        }
    }
    let handle = FACADE_VERIFY_HANDLES.with(|slot| slot.borrow_mut().take());
    let handle = handle.ok_or_else(|| JsValue::from_str("verification_facade_join：无在途句柄"))?;
    handle
        .join()
        .map_err(|error| JsValue::from_str(&format!("verification_facade_join 失败：{error}")))
}

thread_local! {
    static FACADE_VERIFY_HANDLES: RefCell<Option<libos::thread_facade::JoinHandle<u32>>> =
        const { RefCell::new(None) };
}

thread_local! {
    static FACADE_VERIFY_DEATH: RefCell<Option<u32>> = const { RefCell::new(None) };
}

thread_local! {
    static WORLD_STOP_PROBE: RefCell<Option<Box<engine::runtime::world::WorldStopProbe>>> =
        const { RefCell::new(None) };
}

/// 验证专用：每个独立engine实例仅准备一个短World case及其共享阶段观测字。
#[wasm_bindgen]
pub fn verification_world_stop_prepare(mode: u32) -> Result<u32, JsValue> {
    WORLD_STOP_PROBE.with(|store| {
        let mut store = store.borrow_mut();
        if store.is_some() {
            return Err(JsValue::from_str("World stop probe已准备，必须换独立实例"));
        }
        let probe = Box::new(
            engine::runtime::world::WorldStopProbe::new(mode)
                .map_err(|error| JsValue::from_str(&error))?,
        );
        let address = probe.address();
        *store = Some(probe);
        Ok(address)
    })
}

/// 验证专用：同一dispatcher调用真实World构造、永久停止及join；不创建GameSession。
#[wasm_bindgen]
pub fn verification_world_stop_run(mode: u32) -> Result<String, JsValue> {
    WORLD_STOP_PROBE.with(|store| {
        let store = store.borrow();
        let probe = store
            .as_ref()
            .ok_or_else(|| JsValue::from_str("World stop probe尚未准备"))?;
        engine::runtime::world::verify_world_stop(mode, probe)
            .map_err(|error| JsValue::from_str(&error))
    })
}

thread_local! {
    static WATCHDOG_PROBE: RefCell<Option<std::sync::Arc<engine::runtime::watchdog_verification::WatchdogProbe>>> =
        const { RefCell::new(None) };
}

/// 验证专用：首次实际收件前准备共享阶段字，不替代生产 watchdog。
#[wasm_bindgen]
pub fn verification_watchdog_prepare(mode: u32) -> Result<u32, JsValue> {
    WATCHDOG_PROBE.with(|store| {
        let mut store = store.borrow_mut();
        if store.is_some() {
            return Err(JsValue::from_str("watchdog probe 已准备，必须换独立实例"));
        }
        let probe = std::sync::Arc::new(
            engine::runtime::watchdog_verification::WatchdogProbe::new(mode)
                .map_err(|error| JsValue::from_str(&error))?,
        );
        engine::runtime::watchdog_verification::WatchdogProbe::install_panic_probe(&probe);
        let address = probe.address();
        *store = Some(probe);
        Ok(address)
    })
}

/// 验证专用：执行三种原生产入口中的一种，保留 FIFO 和排空后断连断言。
#[wasm_bindgen]
pub fn verification_watchdog_run(mode: u32) -> Result<String, JsValue> {
    WATCHDOG_PROBE.with(|store| {
        let store = store.borrow();
        let probe = store
            .as_ref()
            .ok_or_else(|| JsValue::from_str("watchdog probe 尚未准备"))?;
        engine::runtime::watchdog_verification::verify_watchdog_recv(mode, probe)
            .map_err(|error| JsValue::from_str(&error))
    })
}

thread_local! {
    static WATCHDOG_WAIT_PROBE: RefCell<Option<std::sync::Arc<engine::runtime::watchdog_wait_verification::WaitProbe>>> =
        const { RefCell::new(None) };
}

/// 验证专用：同一 memory 一次准备实际收件边界 probe，配置仍由调用者显式初始化。
#[wasm_bindgen]
pub fn verification_watchdog_wait_prepare(mode: u32) -> Result<u32, JsValue> {
    WATCHDOG_WAIT_PROBE.with(|store| {
        let mut store = store.borrow_mut();
        if store.is_some() {
            return Err(JsValue::from_str("wait probe 已准备，必须换独立 memory"));
        }
        let probe = std::sync::Arc::new(
            engine::runtime::watchdog_wait_verification::WaitProbe::new(mode)
                .map_err(|error| JsValue::from_str(&error))?,
        );
        let address = probe.address();
        *store = Some(probe);
        Ok(address)
    })
}

/// 验证专用：执行实际相位/Hot/quiet/裸 recv 选路与返回前过滤；不模拟 clock/channel。
#[wasm_bindgen]
pub fn verification_watchdog_wait_boundary(mode: u32) -> Result<String, JsValue> {
    WATCHDOG_WAIT_PROBE.with(|store| {
        let probe = store
            .borrow()
            .as_ref()
            .cloned()
            .ok_or_else(|| JsValue::from_str("wait probe 尚未准备"))?;
        engine::runtime::watchdog_wait_verification::verify_wait_boundary(mode, probe)
            .map_err(|error| JsValue::from_str(&error))
    })
}
