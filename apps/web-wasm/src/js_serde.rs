//! serde-wasm-bindgen 的递归适配器：所有 map 都输出 null-prototype 普通对象。

use serde::{ser::Impossible, Serialize, Serializer};
use std::collections::HashSet;
use std::fmt;
use wasm_bindgen::{JsCast, JsValue};

/// 所有 Rust map 都经过此入口，避免 serde-wasm-bindgen 默认生成 JS Map。
pub(crate) fn to_js<T: Serialize>(value: &T) -> Result<JsValue, JsValue> {
    value
        .serialize(JsSerializer::new())
        .map_err(|error| JsValue::from_str(&error.to_string()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MapKeyError(String);

impl fmt::Display for MapKeyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for MapKeyError {}

impl serde::ser::Error for MapKeyError {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self(message.to_string())
    }
}

#[derive(Default)]
struct PlainMapKeys {
    seen: HashSet<String>,
}

impl PlainMapKeys {
    fn insert(&mut self, key: String) -> Result<(), MapKeyError> {
        if !self.seen.insert(key.clone()) {
            return Err(MapKeyError(format!("map key 字符串化后重复：{key}")));
        }
        Ok(())
    }
}

struct MapKeySerializer;

macro_rules! integer_key {
    ($method:ident, $type:ty) => {
        fn $method(self, value: $type) -> Result<Self::Ok, Self::Error> {
            Ok(value.to_string())
        }
    };
}

impl Serializer for MapKeySerializer {
    type Ok = String;
    type Error = MapKeyError;
    type SerializeSeq = Impossible<Self::Ok, Self::Error>;
    type SerializeTuple = Impossible<Self::Ok, Self::Error>;
    type SerializeTupleStruct = Impossible<Self::Ok, Self::Error>;
    type SerializeTupleVariant = Impossible<Self::Ok, Self::Error>;
    type SerializeMap = Impossible<Self::Ok, Self::Error>;
    type SerializeStruct = Impossible<Self::Ok, Self::Error>;
    type SerializeStructVariant = Impossible<Self::Ok, Self::Error>;

    integer_key!(serialize_i8, i8);
    integer_key!(serialize_i16, i16);
    integer_key!(serialize_i32, i32);
    integer_key!(serialize_i64, i64);
    integer_key!(serialize_i128, i128);
    integer_key!(serialize_u8, u8);
    integer_key!(serialize_u16, u16);
    integer_key!(serialize_u32, u32);
    integer_key!(serialize_u64, u64);
    integer_key!(serialize_u128, u128);

    fn serialize_bool(self, _: bool) -> Result<Self::Ok, Self::Error> {
        Err(MapKeyError("不支持 bool map key".into()))
    }

    fn serialize_f32(self, _: f32) -> Result<Self::Ok, Self::Error> {
        Err(MapKeyError("不支持 f32 map key".into()))
    }

    fn serialize_f64(self, _: f64) -> Result<Self::Ok, Self::Error> {
        Err(MapKeyError("不支持 f64 map key".into()))
    }

    fn serialize_char(self, value: char) -> Result<Self::Ok, Self::Error> {
        Ok(value.to_string())
    }

    fn serialize_str(self, value: &str) -> Result<Self::Ok, Self::Error> {
        Ok(value.to_owned())
    }

    fn serialize_bytes(self, _: &[u8]) -> Result<Self::Ok, Self::Error> {
        Err(MapKeyError("不支持 bytes map key".into()))
    }

    fn serialize_none(self) -> Result<Self::Ok, Self::Error> {
        Err(MapKeyError("不支持 None map key".into()))
    }

    fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<Self::Ok, Self::Error> {
        Err(MapKeyError("不支持 Option map key".into()))
    }

    fn serialize_unit(self) -> Result<Self::Ok, Self::Error> {
        Err(MapKeyError("不支持 unit map key".into()))
    }

    fn serialize_unit_struct(self, _: &'static str) -> Result<Self::Ok, Self::Error> {
        Err(MapKeyError("不支持 unit struct map key".into()))
    }

    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        value.serialize(self)
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Err(MapKeyError("不支持 sequence map key".into()))
    }

    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Err(MapKeyError("不支持 tuple map key".into()))
    }

    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Err(MapKeyError("不支持 tuple struct map key".into()))
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Err(MapKeyError("不支持 tuple variant map key".into()))
    }

    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
    ) -> Result<Self::Ok, Self::Error> {
        Err(MapKeyError("不支持 unit variant map key".into()))
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<Self::Ok, Self::Error> {
        Err(MapKeyError("不支持 newtype variant map key".into()))
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Err(MapKeyError("不支持 map map key".into()))
    }

    fn serialize_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        Err(MapKeyError("不支持 struct map key".into()))
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Err(MapKeyError("不支持 struct variant map key".into()))
    }
}

struct JsSerializer {
    serializer: serde_wasm_bindgen::Serializer,
}

impl JsSerializer {
    fn new() -> Self {
        Self {
            serializer: serde_wasm_bindgen::Serializer::new()
                .serialize_missing_as_null(true)
                .serialize_large_number_types_as_bigints(true),
        }
    }
}

macro_rules! delegate_scalar {
    ($method:ident, $type:ty) => {
        fn $method(self, value: $type) -> Result<Self::Ok, Self::Error> {
            self.serializer.$method(value)
        }
    };
}

impl Serializer for JsSerializer {
    type Ok = JsValue;
    type Error = serde_wasm_bindgen::Error;
    type SerializeSeq = PlainSeqSerializer;
    type SerializeTuple = PlainSeqSerializer;
    type SerializeTupleStruct = Self::SerializeTuple;
    type SerializeTupleVariant = TupleVariantSerializer;
    type SerializeMap = PlainMapSerializer;
    type SerializeStruct = Self::SerializeMap;
    type SerializeStructVariant = StructVariantSerializer;

    delegate_scalar!(serialize_bool, bool);
    delegate_scalar!(serialize_i8, i8);
    delegate_scalar!(serialize_i16, i16);
    delegate_scalar!(serialize_i32, i32);
    delegate_scalar!(serialize_u8, u8);
    delegate_scalar!(serialize_u16, u16);
    delegate_scalar!(serialize_u32, u32);
    delegate_scalar!(serialize_f32, f32);
    delegate_scalar!(serialize_f64, f64);
    delegate_scalar!(serialize_char, char);
    delegate_scalar!(serialize_str, &str);
    delegate_scalar!(serialize_bytes, &[u8]);

    // BigInt 开关按类型生效；JS safe integer 仍须显式输出为 number。
    fn serialize_i64(self, value: i64) -> Result<Self::Ok, Self::Error> {
        const MAX_SAFE: i64 = (1i64 << 53) - 1;
        if (-MAX_SAFE..=MAX_SAFE).contains(&value) {
            self.serializer.serialize_f64(value as f64)
        } else {
            self.serializer.serialize_i64(value)
        }
    }

    fn serialize_u64(self, value: u64) -> Result<Self::Ok, Self::Error> {
        const MAX_SAFE: u64 = (1u64 << 53) - 1;
        if value <= MAX_SAFE {
            self.serializer.serialize_f64(value as f64)
        } else {
            self.serializer.serialize_u64(value)
        }
    }

    fn serialize_i128(self, value: i128) -> Result<Self::Ok, Self::Error> {
        const MAX_SAFE: i128 = (1i128 << 53) - 1;
        if (-MAX_SAFE..=MAX_SAFE).contains(&value) {
            self.serializer.serialize_f64(value as f64)
        } else {
            self.serializer.serialize_i128(value)
        }
    }

    fn serialize_u128(self, value: u128) -> Result<Self::Ok, Self::Error> {
        const MAX_SAFE: u128 = (1u128 << 53) - 1;
        if value <= MAX_SAFE {
            self.serializer.serialize_f64(value as f64)
        } else {
            self.serializer.serialize_u128(value)
        }
    }

    fn serialize_none(self) -> Result<Self::Ok, Self::Error> {
        self.serializer.serialize_none()
    }

    fn serialize_unit(self) -> Result<Self::Ok, Self::Error> {
        self.serializer.serialize_unit()
    }

    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<Self::Ok, Self::Error> {
        value.serialize(self)
    }

    fn serialize_unit_struct(self, name: &'static str) -> Result<Self::Ok, Self::Error> {
        self.serializer.serialize_unit_struct(name)
    }

    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        value.serialize(self)
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Ok(PlainSeqSerializer {
            array: js_sys::Array::new(),
        })
    }

    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Ok(PlainSeqSerializer {
            array: js_sys::Array::new(),
        })
    }

    fn serialize_tuple_struct(
        self,
        _: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        self.serialize_tuple(len)
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Ok(TupleVariantSerializer {
            variant,
            values: js_sys::Array::new(),
        })
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Ok(PlainMapSerializer::new())
    }

    fn serialize_struct(
        self,
        _: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        self.serialize_map(Some(len))
    }

    fn serialize_unit_variant(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
    ) -> Result<Self::Ok, Self::Error> {
        self.serializer.serialize_unit_variant(name, index, variant)
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        let value = value.serialize(self)?;
        let map = PlainMapSerializer::new();
        map.write(variant, &value)?;
        Ok(map.object.into())
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Ok(StructVariantSerializer {
            variant,
            value: PlainMapSerializer::new(),
        })
    }
}

struct TupleVariantSerializer {
    variant: &'static str,
    values: js_sys::Array,
}

impl serde::ser::SerializeTupleVariant for TupleVariantSerializer {
    type Ok = JsValue;
    type Error = serde_wasm_bindgen::Error;

    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.values.push(&value.serialize(JsSerializer::new())?);
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        let map = PlainMapSerializer::new();
        map.write(self.variant, &self.values.into())?;
        Ok(map.object.into())
    }
}

struct StructVariantSerializer {
    variant: &'static str,
    value: PlainMapSerializer,
}

impl serde::ser::SerializeStructVariant for StructVariantSerializer {
    type Ok = JsValue;
    type Error = serde_wasm_bindgen::Error;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        <PlainMapSerializer as serde::ser::SerializeStruct>::serialize_field(
            &mut self.value,
            key,
            value,
        )
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        let value = <PlainMapSerializer as serde::ser::SerializeStruct>::end(self.value)?;
        let map = PlainMapSerializer::new();
        map.write(self.variant, &value)?;
        Ok(map.object.into())
    }
}

struct PlainSeqSerializer {
    array: js_sys::Array,
}

impl serde::ser::SerializeSeq for PlainSeqSerializer {
    type Ok = JsValue;
    type Error = serde_wasm_bindgen::Error;

    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.array.push(&value.serialize(JsSerializer::new())?);
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        Ok(self.array.into())
    }
}

impl serde::ser::SerializeTuple for PlainSeqSerializer {
    type Ok = JsValue;
    type Error = serde_wasm_bindgen::Error;

    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        <Self as serde::ser::SerializeSeq>::serialize_element(self, value)
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        <Self as serde::ser::SerializeSeq>::end(self)
    }
}

struct PlainMapSerializer {
    object: js_sys::Object,
    keys: PlainMapKeys,
    pending_key: Option<String>,
}

impl PlainMapSerializer {
    fn new() -> Self {
        Self {
            // js-sys 的 Object::create 接收 &Object；JS null 在此仅作为原型占位值。
            object: js_sys::Object::create(JsValue::NULL.unchecked_ref()),
            keys: PlainMapKeys::default(),
            pending_key: None,
        }
    }

    fn write(&self, key: &str, value: &JsValue) -> Result<(), serde_wasm_bindgen::Error> {
        let written = js_sys::Reflect::set(&self.object, &JsValue::from_str(key), value)
            .map_err(|error| serde_wasm_bindgen::Error::new(js_error_text(error)))?;
        if written {
            Ok(())
        } else {
            Err(serde_wasm_bindgen::Error::new(format!(
                "无法写入 map key：{key}"
            )))
        }
    }
}

fn js_error_text(error: JsValue) -> String {
    error.as_string().unwrap_or_else(|| format!("{error:?}"))
}

impl serde::ser::SerializeTupleStruct for PlainSeqSerializer {
    type Ok = JsValue;
    type Error = serde_wasm_bindgen::Error;

    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        <Self as serde::ser::SerializeSeq>::serialize_element(self, value)
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        <Self as serde::ser::SerializeSeq>::end(self)
    }
}

impl serde::ser::SerializeStruct for PlainMapSerializer {
    type Ok = JsValue;
    type Error = serde_wasm_bindgen::Error;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        <Self as serde::ser::SerializeMap>::serialize_entry(self, key, value)
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        <Self as serde::ser::SerializeMap>::end(self)
    }
}

impl serde::ser::SerializeMap for PlainMapSerializer {
    type Ok = JsValue;
    type Error = serde_wasm_bindgen::Error;

    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), Self::Error> {
        let key = key
            .serialize(MapKeySerializer)
            .map_err(serde_wasm_bindgen::Error::new)?;
        self.keys
            .insert(key.clone())
            .map_err(serde_wasm_bindgen::Error::new)?;
        self.pending_key = Some(key);
        Ok(())
    }

    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        let key = self
            .pending_key
            .take()
            .ok_or_else(|| serde_wasm_bindgen::Error::new("map value 缺少已序列化 key"))?;
        let value = value.serialize(JsSerializer::new())?;
        self.write(&key, &value)
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        Ok(self.object.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::session::protocol::{EngineUpdate, TickBatch, TickFrame, TickTimeseriesPayload};
    use engine::{AccountId, Money, SaveSlot, Snapshot, StockId};
    use std::collections::BTreeMap;

    fn key<T: Serialize>(value: &T) -> Result<String, MapKeyError> {
        value.serialize(MapKeySerializer)
    }

    #[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
    enum MixedKey {
        Number(u64),
        Text(String),
    }

    impl Serialize for MixedKey {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            match self {
                Self::Number(value) => serializer.serialize_newtype_struct("Number", value),
                Self::Text(value) => serializer.serialize_newtype_struct("Text", value),
            }
        }
    }

    #[test]
    fn browser_test_exports_require_opt_in_feature() {
        let source = include_str!("js_serde.rs");
        assert!(source.contains(
            "#[cfg(all(target_arch = \"wasm32\", any(test, feature = \"serde-browser-tests\")))]\nmod wasm_tests"
        ));
        for name in [
            "js_serde_wasm_test_count",
            "js_serde_wasm_test_name",
            "run_js_serde_wasm_test",
        ] {
            assert!(source.contains(&format!(
                "#[cfg(feature = \"serde-browser-tests\")]\n    #[wasm_bindgen]\n    pub fn {name}"
            )));
        }
    }

    #[test]
    fn js_serde_key_serializer_uses_canonical_decimal_for_integer_keys() {
        assert_eq!(key(&StockId(0)).unwrap(), "0");
        assert_eq!(key(&StockId(1)).unwrap(), "1");
        assert_eq!(key(&StockId(u32::MAX)).unwrap(), "4294967295");
        assert_eq!(key(&AccountId(0)).unwrap(), "0");
        assert_eq!(
            key(&AccountId((1u64 << 53) - 1)).unwrap(),
            "9007199254740991"
        );
        assert_eq!(key(&AccountId(u64::MAX)).unwrap(), "18446744073709551615");
        assert_eq!(key(&'x').unwrap(), "x");
    }

    #[test]
    fn js_serde_key_serializer_rejects_unsupported_key_types() {
        assert!(key(&true).is_err());
        assert!(!(1.5f64).to_string().is_empty());
        assert!(key(&1.5f64).is_err());
        assert!(key(&Some(1u32)).is_err());
    }

    #[test]
    fn js_serde_map_keys_reject_normalized_duplicates() {
        let mut keys = PlainMapKeys::default();
        keys.insert("1".into()).unwrap();
        assert!(keys.insert("1".into()).is_err());
    }

    #[test]
    fn js_serde_json_shape_preserves_snapshot_update_and_save_maps() {
        let mut setup =
            crate::session_fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
        setup.npcs.retail_count = 0;
        setup.npcs.inst_count = 0;
        setup.npcs.hot_count = 0;
        setup.history_len = 1;
        let session = engine::GameSession::new(setup, 42).unwrap();
        let snapshot: Snapshot = session.snapshot();
        let snapshot_json = serde_json::to_value(&snapshot).unwrap();
        assert!(snapshot_json["markets"].get("0").is_some());
        assert!(snapshot_json["accounts"].get("0").is_some());
        assert!(snapshot_json["markets"]["0"]["last_price"].is_string());

        let update = EngineUpdate::TickBatch(Box::new(TickBatch {
            frames: vec![std::sync::Arc::new(TickFrame {
                tick: 0,
                facts: Vec::new(),
                timeseries_payload: TickTimeseriesPayload::default(),
                seq_from: 0,
                seq_to: 0,
            })],
            runtime_snapshot: Some(snapshot.clone()),
            runtime_delta: None,
        }));
        let update_json = serde_json::to_value(&update).unwrap();
        assert!(update_json["TickBatch"]["runtime_snapshot"]["accounts"]
            .get("0")
            .is_some());

        let save: SaveSlot = session.save().unwrap();
        let save_json = serde_json::to_value(&save).unwrap();
        assert!(save_json["snapshot"]["markets"].get("0").is_some());
        assert!(save_json["snapshot"]["accounts"].get("0").is_some());
        assert!(save_json["price_history"].get("0").is_some());
        assert!(save_json["npc_attention"].as_object().is_some());
        assert_eq!(save_json["seed"], "42");
        assert!(save_json["snapshot"]["markets"]["0"]["last_price"].is_string());
    }

    #[test]
    fn js_serde_json_shape_preserves_money_and_u64_string_strategy() {
        let mut map = BTreeMap::new();
        map.insert(AccountId(u64::MAX), Money::from_cents(-123));
        let value = serde_json::to_value(map).unwrap();
        assert_eq!(value["18446744073709551615"], "-123");
        assert_eq!(
            serde_json::to_value(AccountId(u64::MAX)).unwrap(),
            "18446744073709551615"
        );
    }

    #[test]
    fn js_serde_mixed_numeric_and_string_keys_can_be_detected_before_object_write() {
        let mut keys = PlainMapKeys::default();
        keys.insert(key(&MixedKey::Number(1)).unwrap()).unwrap();
        assert!(keys
            .insert(key(&MixedKey::Text("1".into())).unwrap())
            .is_err());
    }
}

#[cfg(all(target_arch = "wasm32", any(test, feature = "serde-browser-tests")))]
mod wasm_tests {
    use super::*;
    use engine::{AccountId, Money, StockId};
    use js_sys::{Object, Reflect};
    use std::collections::BTreeMap;
    #[cfg(feature = "serde-browser-tests")]
    use wasm_bindgen::prelude::wasm_bindgen;
    use wasm_bindgen::JsValue;
    #[cfg(test)]
    use wasm_bindgen_test::wasm_bindgen_test;

    #[derive(Serialize)]
    struct Nested {
        values: BTreeMap<StockId, Vec<(Money, BTreeMap<AccountId, Money>)>>,
    }

    #[derive(Serialize)]
    enum DeepEnum {
        Unit,
        Newtype(BTreeMap<StockId, Money>),
        Tuple(BTreeMap<StockId, Money>, u32),
        Struct { values: BTreeMap<StockId, Money> },
    }

    fn assert_plain_object(value: &JsValue) {
        assert!(value.is_object());
        assert!(JsValue::from(Object::get_prototype_of(value)).is_null());
    }

    #[cfg_attr(test, wasm_bindgen_test)]
    fn js_serde_empty_and_nested_maps_are_plain_objects() {
        let empty = BTreeMap::<StockId, Money>::new();
        let value = to_js(&empty).unwrap();
        assert_plain_object(&value);
        assert_eq!(Reflect::own_keys(&value).unwrap().length(), 0);

        let value = to_js(&Nested {
            values: [(
                StockId(0),
                vec![(
                    Money::from_cents(7),
                    BTreeMap::from([(AccountId(0), Money::from_cents(8))]),
                )],
            )]
            .into(),
        })
        .unwrap();
        let values = Reflect::get(&value, &JsValue::from_str("values")).unwrap();
        assert_plain_object(&values);
        let zero = Reflect::get(&values, &JsValue::from_str("0")).unwrap();
        assert!(zero.is_array());
        let tuple = Reflect::get(&zero, &JsValue::from(0)).unwrap();
        assert!(tuple.is_array());
        let inner = Reflect::get(&tuple, &JsValue::from(1)).unwrap();
        assert_plain_object(&inner);
    }

    #[cfg_attr(test, wasm_bindgen_test)]
    fn js_serde_map_keys_are_canonical_and_lossless() {
        let stocks = BTreeMap::from([
            (StockId(0), Money::ZERO),
            (StockId(1), Money::ZERO),
            (StockId(u32::MAX), Money::ZERO),
        ]);
        let value = to_js(&stocks).unwrap();
        for key in ["0", "1", "4294967295"] {
            assert!(Reflect::has(&value, &JsValue::from_str(key)).unwrap());
        }
        let accounts = BTreeMap::from([
            (AccountId(0), Money::ZERO),
            (AccountId((1u64 << 53) - 1), Money::ZERO),
            (AccountId(u64::MAX), Money::ZERO),
        ]);
        let value = to_js(&accounts).unwrap();
        for key in ["0", "9007199254740991", "18446744073709551615"] {
            assert!(Reflect::has(&value, &JsValue::from_str(key)).unwrap());
        }
    }

    #[cfg_attr(test, wasm_bindgen_test)]
    fn js_serde_dangerous_string_keys_are_own_data_properties() {
        let value = to_js(&BTreeMap::from([
            ("__proto__".to_string(), 1u32),
            ("constructor".to_string(), 2u32),
            ("prototype".to_string(), 3u32),
        ]))
        .unwrap();
        assert_plain_object(&value);
        for key in ["__proto__", "constructor", "prototype"] {
            assert!(Reflect::has(&value, &JsValue::from_str(key)).unwrap());
            assert!(Reflect::get(&value, &JsValue::from_str(key))
                .unwrap()
                .as_f64()
                .is_some());
        }
    }

    #[cfg_attr(test, wasm_bindgen_test)]
    fn js_serde_deep_struct_vec_tuple_and_enum_maps_are_intercepted() {
        assert_eq!(to_js(&DeepEnum::Unit).unwrap(), JsValue::from_str("Unit"));
        let newtype = to_js(&DeepEnum::Newtype(BTreeMap::from([(
            StockId(1),
            Money::ZERO,
        )])))
        .unwrap();
        assert_plain_object(&newtype);
        let newtype_map = Reflect::get(&newtype, &JsValue::from_str("Newtype")).unwrap();
        assert_plain_object(&newtype_map);
        assert_eq!(
            Reflect::get(&newtype_map, &JsValue::from_str("1")).unwrap(),
            JsValue::from_str("0")
        );

        let enum_tuple = to_js(&DeepEnum::Tuple(
            BTreeMap::from([(StockId(2), Money::ZERO)]),
            3,
        ))
        .unwrap();
        assert_plain_object(&enum_tuple);
        let tuple_arr = Reflect::get(&enum_tuple, &JsValue::from_str("Tuple")).unwrap();
        assert!(tuple_arr.is_array());
        let tuple_map = Reflect::get(&tuple_arr, &JsValue::from(0)).unwrap();
        assert_plain_object(&tuple_map);
        assert_eq!(
            Reflect::get(&tuple_map, &JsValue::from_str("2")).unwrap(),
            JsValue::from_str("0")
        );
        assert_eq!(
            Reflect::get(&tuple_arr, &JsValue::from(1))
                .unwrap()
                .as_f64(),
            Some(3.0)
        );

        let enum_struct = to_js(&DeepEnum::Struct {
            values: BTreeMap::from([(StockId(3), Money::ZERO)]),
        })
        .unwrap();
        assert_plain_object(&enum_struct);
        let struct_inner = Reflect::get(&enum_struct, &JsValue::from_str("Struct")).unwrap();
        assert_plain_object(&struct_inner);
        let struct_map = Reflect::get(&struct_inner, &JsValue::from_str("values")).unwrap();
        assert_plain_object(&struct_map);
        assert_eq!(
            Reflect::get(&struct_map, &JsValue::from_str("3")).unwrap(),
            JsValue::from_str("0")
        );

        let tuple = (
            BTreeMap::<StockId, Money>::new(),
            BTreeMap::<StockId, Money>::new(),
        );
        let js = to_js(&tuple).unwrap();
        assert_plain_object(&Reflect::get(&js, &JsValue::from(0)).unwrap());
    }

    #[cfg_attr(test, wasm_bindgen_test)]
    fn js_serde_missing_as_null_and_money_strings_are_preserved() {
        let value = to_js(&(None::<u32>, Money::from_cents(-9), AccountId(u64::MAX))).unwrap();
        assert!(Reflect::get(&value, &JsValue::from(0)).unwrap().is_null());
        assert_eq!(
            Reflect::get(&value, &JsValue::from(1)).unwrap(),
            JsValue::from_str("-9")
        );
        assert_eq!(
            Reflect::get(&value, &JsValue::from(2)).unwrap(),
            JsValue::from_str("18446744073709551615")
        );
    }

    #[cfg_attr(test, wasm_bindgen_test)]
    fn js_serde_bare_u64_i64_and_struct_option_none_match_js_contract() {
        const MAX_SAFE: u64 = (1u64 << 53) - 1;
        const OVER_SAFE: u64 = 1u64 << 53;

        let u_safe = to_js(&MAX_SAFE).unwrap();
        assert_eq!(u_safe.js_typeof(), JsValue::from_str("number"));
        assert_eq!(u_safe.as_f64(), Some(MAX_SAFE as f64));

        let u_over = to_js(&OVER_SAFE).unwrap();
        assert_eq!(u_over.js_typeof(), JsValue::from_str("bigint"));

        let i_safe_pos = to_js(&(MAX_SAFE as i64)).unwrap();
        assert_eq!(i_safe_pos.js_typeof(), JsValue::from_str("number"));
        assert_eq!(i_safe_pos.as_f64(), Some(MAX_SAFE as f64));

        let i_safe_neg = to_js(&(-(MAX_SAFE as i64))).unwrap();
        assert_eq!(i_safe_neg.js_typeof(), JsValue::from_str("number"));
        assert_eq!(i_safe_neg.as_f64(), Some(-(MAX_SAFE as f64)));

        let i_over_pos = to_js(&(OVER_SAFE as i64)).unwrap();
        assert_eq!(i_over_pos.js_typeof(), JsValue::from_str("bigint"));

        let i_over_neg = to_js(&(-(OVER_SAFE as i64))).unwrap();
        assert_eq!(i_over_neg.js_typeof(), JsValue::from_str("bigint"));

        #[derive(Serialize)]
        struct WithOptional {
            present: Option<u32>,
            absent: Option<u32>,
        }
        let opt_js = to_js(&WithOptional {
            present: Some(42),
            absent: None,
        })
        .unwrap();
        assert_plain_object(&opt_js);
        assert!(Reflect::has(&opt_js, &JsValue::from_str("present")).unwrap());
        assert_eq!(
            Reflect::get(&opt_js, &JsValue::from_str("present"))
                .unwrap()
                .as_f64(),
            Some(42.0)
        );
        assert!(Reflect::has(&opt_js, &JsValue::from_str("absent")).unwrap());
        assert!(Reflect::get(&opt_js, &JsValue::from_str("absent"))
            .unwrap()
            .is_null());
    }

    #[cfg_attr(test, wasm_bindgen_test)]
    fn js_serde_real_snapshot_tick_batch_and_save_slot_match_json_contract() {
        let setup =
            crate::session_fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
        let mut registry = crate::SessionRegistry::default();
        let handle = registry.create(setup, 7).unwrap();

        let snap = registry
            .with_session(handle, |session| session.snapshot())
            .unwrap();
        let snap_js = to_js(&snap).unwrap();
        assert_plain_object(&snap_js);
        assert_plain_object(&Reflect::get(&snap_js, &JsValue::from_str("markets")).unwrap());
        assert_plain_object(&Reflect::get(&snap_js, &JsValue::from_str("accounts")).unwrap());
        let snap_json: serde_json::Value = serde_json::from_str(
            &js_sys::JSON::stringify(&snap_js)
                .unwrap()
                .as_string()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(snap_json, serde_json::to_value(&snap).unwrap());

        let update = registry.step_update(handle).unwrap();
        let update_js = to_js(&update).unwrap();
        assert_plain_object(&update_js);
        let batch_js = Reflect::get(&update_js, &JsValue::from_str("TickBatch")).unwrap();
        assert_plain_object(&batch_js);
        let update_json: serde_json::Value = serde_json::from_str(
            &js_sys::JSON::stringify(&update_js)
                .unwrap()
                .as_string()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(update_json, serde_json::to_value(&update).unwrap());

        let save = registry
            .with_session(handle, |session| session.game().save().unwrap())
            .unwrap();
        let save_js = to_js(&save).unwrap();
        assert_plain_object(&save_js);
        assert_plain_object(&Reflect::get(&save_js, &JsValue::from_str("resting_orders")).unwrap());
        let save_json: serde_json::Value = serde_json::from_str(
            &js_sys::JSON::stringify(&save_js)
                .unwrap()
                .as_string()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(save_json, serde_json::to_value(&save).unwrap());
    }

    #[cfg(feature = "serde-browser-tests")]
    #[wasm_bindgen]
    pub fn js_serde_wasm_test_count() -> u32 {
        super::browser_test_registry::NAMES.len() as u32
    }

    #[cfg(feature = "serde-browser-tests")]
    #[wasm_bindgen]
    pub fn js_serde_wasm_test_name(index: u32) -> Result<String, JsValue> {
        super::browser_test_registry::name(index)
            .map(str::to_owned)
            .map_err(|message| JsValue::from_str(&message))
    }

    #[cfg(feature = "serde-browser-tests")]
    #[wasm_bindgen]
    pub fn run_js_serde_wasm_test(index: u32) -> Result<(), JsValue> {
        let name = super::browser_test_registry::name(index)
            .map_err(|message| JsValue::from_str(&message))?;
        match name {
            "js_serde_empty_and_nested_maps_are_plain_objects" => {
                js_serde_empty_and_nested_maps_are_plain_objects()
            }
            "js_serde_map_keys_are_canonical_and_lossless" => {
                js_serde_map_keys_are_canonical_and_lossless()
            }
            "js_serde_dangerous_string_keys_are_own_data_properties" => {
                js_serde_dangerous_string_keys_are_own_data_properties()
            }
            "js_serde_deep_struct_vec_tuple_and_enum_maps_are_intercepted" => {
                js_serde_deep_struct_vec_tuple_and_enum_maps_are_intercepted()
            }
            "js_serde_missing_as_null_and_money_strings_are_preserved" => {
                js_serde_missing_as_null_and_money_strings_are_preserved()
            }
            "js_serde_bare_u64_i64_and_struct_option_none_match_js_contract" => {
                js_serde_bare_u64_i64_and_struct_option_none_match_js_contract()
            }
            "js_serde_real_snapshot_tick_batch_and_save_slot_match_json_contract" => {
                js_serde_real_snapshot_tick_batch_and_save_slot_match_json_contract()
            }
            _ => {
                return Err(JsValue::from_str(&format!(
                    "js_serde wasm test 分派失败：未知函数名 {name}"
                )))
            }
        }
        Ok(())
    }
}

#[cfg(feature = "serde-browser-tests")]
mod browser_test_registry {
    pub(super) const NAMES: [&str; 7] = [
        "js_serde_empty_and_nested_maps_are_plain_objects",
        "js_serde_map_keys_are_canonical_and_lossless",
        "js_serde_dangerous_string_keys_are_own_data_properties",
        "js_serde_deep_struct_vec_tuple_and_enum_maps_are_intercepted",
        "js_serde_missing_as_null_and_money_strings_are_preserved",
        "js_serde_bare_u64_i64_and_struct_option_none_match_js_contract",
        "js_serde_real_snapshot_tick_batch_and_save_slot_match_json_contract",
    ];

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(super) fn name(index: u32) -> Result<&'static str, String> {
        NAMES.get(index as usize).copied().ok_or_else(|| {
            format!(
                "js_serde wasm test index 越界：{index}，合法范围为 0..{}",
                NAMES.len()
            )
        })
    }

    #[test]
    fn browser_test_registry_lists_each_test_once() {
        assert_eq!(NAMES.len(), 7);
        assert_eq!(
            NAMES
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            NAMES.len()
        );
        assert_eq!(name(0).unwrap(), NAMES[0]);
        assert_eq!(name(6).unwrap(), NAMES[6]);
    }

    #[test]
    fn browser_test_registry_rejects_invalid_index() {
        assert!(name(7).unwrap_err().contains("7"));
        assert!(name(u32::MAX).unwrap_err().contains("4294967295"));
    }
}
