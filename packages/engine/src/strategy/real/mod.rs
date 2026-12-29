//! Real 沿用原有决策内核和参数结构，保留旧路径的重导出。
pub(crate) use super::data::decide_data_with_queue_access;
pub use super::data::{decide_data, StrategyData};
