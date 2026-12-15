//! 权威线程到独立归档 Worker 的非阻塞交接；不在推进线程编码存档。
use super::{error, to_js};
use engine::session::{
    checkpoint::{
        ArchiveAuthority, ArchiveWriteFence, CapturedCheckpoint, CheckpointKey, ReceiptOutcome,
    },
    protocol::{CivilUpdate, ProtocolSession},
};
use libos::{
    observer_mailbox::{self, Receiver, Sender, TryRecvError},
    wake_epoch::WakeEpoch,
};
use serde::Serialize;
use std::{
    io::{self, BufWriter, Write},
    num::NonZeroUsize,
    sync::{Arc, Mutex},
};
use wasm_bindgen::prelude::*;

struct Consumer {
    rx: Receiver<CapturedCheckpoint>,
    fence: ArchiveWriteFence,
    writing: Option<CheckpointKey>,
    wake: Arc<WakeEpoch>,
}
static CONSUMER: Mutex<Option<Consumer>> = Mutex::new(None);
pub(super) struct ArchivePort {
    tx: Sender<CapturedCheckpoint>,
    wake: Arc<WakeEpoch>,
    pub generation: u64,
    pub writer_epoch: u64,
    order: ArchiveAuthority,
    #[cfg(feature = "verification-harness")]
    reject_next: bool,
}

impl ArchivePort {
    pub fn open(generation: u64, writer_epoch: u64) -> Result<Self, JsValue> {
        let mut consumer = CONSUMER.lock().map_err(|_| error("归档邮箱锁损坏"))?;
        if consumer.is_some() {
            return Err(error("旧归档任务尚未释放"));
        }
        // 浏览器只有一个快速槽写者，上一份收到回执后才捕获下一份。
        let (tx, rx) = observer_mailbox::channel(NonZeroUsize::MIN);
        let wake = Arc::new(WakeEpoch::new());
        *consumer = Some(Consumer {
            rx,
            fence: ArchiveWriteFence::default(),
            writing: None,
            wake: Arc::clone(&wake),
        });
        Ok(Self {
            tx,
            wake,
            generation,
            writer_epoch,
            order: ArchiveAuthority::new(generation, writer_epoch),
            #[cfg(feature = "verification-harness")]
            reject_next: false,
        })
    }

    #[cfg(feature = "verification-harness")]
    pub fn reject_next_enqueue(&mut self) {
        self.reject_next = true;
    }

    pub fn latest_staged(&self) -> Option<u64> {
        self.order.latest_staged().map(|key| key.seq)
    }
    #[cfg(feature = "verification-harness")]
    pub fn trace(&self) -> engine::session::checkpoint::ArchiveTrace {
        self.order.trace()
    }
    pub fn backpressured(&self) -> bool {
        self.order.pending_count() != 0
    }
    pub fn is_blocked(&self) -> bool {
        self.order.is_blocked()
    }
    pub fn blocked_reason(&self) -> Option<&str> {
        self.order.blocked_reason()
    }
    pub fn block(&mut self, reason: String) {
        self.order.block(reason);
    }
    pub fn close(&self) {
        self.wake.close();
    }
    pub fn ensure_drained(&self) -> Result<(), String> {
        self.order.ensure_drained()
    }

    pub fn receive(
        &mut self,
        sequence: u64,
        result: Result<(), String>,
    ) -> Result<ReceiptOutcome, String> {
        self.order
            .complete_sequence(self.generation, self.writer_epoch, sequence, result)
    }

    pub fn try_stage(
        &mut self,
        session: &ProtocolSession,
        update: &CivilUpdate,
    ) -> Result<(), String> {
        let tx = &self.tx;
        let wake = &self.wake;
        #[cfg(feature = "verification-harness")]
        let reject = std::mem::take(&mut self.reject_next);
        self.order.stage(session, update, |value| {
            #[cfg(feature = "verification-harness")]
            if reject {
                return Err("验收注入：归档传输队列满".into());
            }
            tx.try_send(value).map_err(|error| {
                let (description, rejected) = match error {
                    observer_mailbox::TrySendError::Full(value) => {
                        ("日终归档队列已满，当前候选未写入", value)
                    }
                    observer_mailbox::TrySendError::Disconnected(value) => {
                        ("日终归档任务已退出，当前候选未写入", value)
                    }
                };
                libos::deferred_drop::defer(rejected);
                description.to_owned()
            })?;
            wake.notify();
            Ok(())
        })
    }
}

impl Drop for ArchivePort {
    fn drop(&mut self) {
        self.wake.close();
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum WireCheckpoint {
    Closed,
    Skipped {
        seq: String,
        message: String,
    },
    #[serde(rename_all = "camelCase")]
    Checkpoint {
        generation: String,
        writer_epoch: String,
        seq: String,
        setup_json: String,
        json_bytes: u64,
        seed: String,
    },
}

#[wasm_bindgen]
pub fn market_archive_signal() -> Result<u32, JsValue> {
    let consumer = CONSUMER.lock().map_err(|_| error("归档邮箱锁损坏"))?;
    consumer
        .as_ref()
        .and_then(|value| value.wake.shared_memory_offset())
        .ok_or_else(|| error("归档邮箱缺少信号"))
}

// 每块复制到归档 Worker 自己的 ArrayBuffer。WASM 只复用写缓冲，不分配整档字符串。
struct ArchiveChunks<'a>(&'a js_sys::Array);

impl Write for ArchiveChunks<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.push(&js_sys::Uint8Array::from(bytes));
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// 在归档线程边序列化边压缩，跨 WASM 边界的正文只有 gzip 字节。
struct JsonEncoder<W: Write> {
    gzip: flate2::write::GzEncoder<W>,
    bytes: u64,
}

impl<W: Write> Write for JsonEncoder<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.gzip.write(bytes)?;
        self.bytes += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.gzip.flush()
    }
}

fn encode_body(output: impl Write, slot: &impl Serialize) -> Result<u64, serde_json::Error> {
    let mut encoder = JsonEncoder {
        gzip: flate2::write::GzEncoder::new(output, flate2::Compression::fast()),
        bytes: 0,
    };
    let mut writer = BufWriter::with_capacity(64 * 1024, &mut encoder);
    serde_json::to_writer(&mut writer, slot)?;
    writer
        .into_inner()
        .map_err(|err| serde_json::Error::io(err.into_error()))?;
    encoder.gzip.finish().map_err(serde_json::Error::io)?;
    Ok(encoder.bytes)
}

#[wasm_bindgen]
pub fn market_archive_take(
    chunks: &js_sys::Array,
    receipts: &js_sys::Array,
) -> Result<JsValue, JsValue> {
    let value = {
        let mut consumer = CONSUMER.lock().map_err(|_| error("归档邮箱锁损坏"))?;
        let consumer = consumer.as_mut().ok_or_else(|| error("归档邮箱尚未安装"))?;
        if consumer.writing.is_some() {
            return Err(error("上一份归档尚未报告存储结果"));
        }
        match consumer.rx.try_recv() {
            Ok(value) => {
                if let Err(message) = consumer.fence.begin(value.key) {
                    let seq = value.key.seq.to_string();
                    libos::deferred_drop::defer(value);
                    return to_js(&WireCheckpoint::Skipped { seq, message });
                }
                consumer.writing = Some(value.key);
                value
            }
            Err(TryRecvError::Empty) if !consumer.wake.is_closed() => return Ok(JsValue::NULL),
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => {
                return to_js(&WireCheckpoint::Closed)
            }
        }
    };
    // 只在归档 Worker 上编码；锁不跨序列化或持久化。
    // 直接编码权威 SaveSlot，与 restore_json 共用 serde 格式，不在 JS 重建对象树。
    // 启动页只需要开局参数，和正文取自同一份不可变候选。
    let encoded = serde_json::to_string(&value.slot.setup).and_then(|setup| {
        let json_bytes = encode_body(ArchiveChunks(chunks), value.slot.as_ref())?;
        // 与引擎移出热簿的集合共用同一筛选规则，尾页与正文一起提交。
        let archive_receipts = matches!(
            value.slot.company_state,
            engine::session::SavedSessionCompanies::LegacyOperations { .. }
        );
        let rows = value
            .slot
            .personal_trade_confirmations
            .iter()
            .filter(|(account, _)| archive_receipts && **account != engine::AccountId(0))
            .collect::<std::collections::BTreeMap<_, _>>();
        let plans = value.slot.plans.archivable_plans().collect::<Vec<_>>();
        if !rows.is_empty() || !plans.is_empty() {
            #[derive(serde::Serialize)]
            struct HistoryPage<R, P> {
                receipts: R,
                plans: P,
            }
            let mut page = BufWriter::with_capacity(64 * 1024, ArchiveChunks(receipts));
            serde_json::to_writer(
                &mut page,
                &HistoryPage {
                    receipts: rows,
                    plans,
                },
            )?;
            page.flush().map_err(serde_json::Error::io)?;
        }
        Ok((setup, json_bytes))
    });
    let (setup_json, json_bytes) = match encoded {
        Ok(setup) => setup,
        Err(source) => {
            let message = format!("日终存档编码失败：{source}");
            market_archive_write_result(value.key.seq, Some(message.clone()))?;
            return to_js(&WireCheckpoint::Skipped {
                seq: value.key.seq.to_string(),
                message,
            });
        }
    };
    to_js(&WireCheckpoint::Checkpoint {
        generation: value.key.generation.to_string(),
        writer_epoch: value.key.writer_epoch.to_string(),
        seq: value.key.seq.to_string(),
        setup_json,
        json_bytes,
        seed: value.slot.seed.to_string(),
    })
}

/// 存储副实例先记录本地顺序围栏，再通知权威线程；不依赖控制消息传送速度。
#[wasm_bindgen]
pub fn market_archive_write_result(sequence: u64, failure: Option<String>) -> Result<(), JsValue> {
    let mut consumer = CONSUMER.lock().map_err(|_| error("归档邮箱锁损坏"))?;
    let consumer = consumer.as_mut().ok_or_else(|| error("归档邮箱尚未安装"))?;
    let key = consumer.writing.ok_or_else(|| error("没有在途归档写入"))?;
    if key.seq != sequence {
        return Err(error("归档写入结果不属于在途候选"));
    }
    consumer.writing = None;
    let result = failure.map_or(Ok(()), Err);
    consumer.fence.finish(key, &result);
    Ok(())
}

#[wasm_bindgen]
pub fn market_archive_release() -> Result<(), JsValue> {
    let mut consumer = CONSUMER.lock().map_err(|_| error("归档邮箱锁损坏"))?;
    if consumer.take().is_none() {
        return Err(error("归档邮箱已释放"));
    }
    Ok(())
}

#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn market_archive_tombstone() -> Result<u32, JsValue> {
    libos::thread_facade::auxiliary_tombstone().map_err(error)
}

#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn market_archive_bind_tombstone(address: u32) -> Result<(), JsValue> {
    libos::thread_facade::bind_auxiliary_tombstone(address).map_err(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consecutive_closed_days_release_previous_snapshot_before_next_capture() {
        let setup =
            crate::session_fixture::civil_setup(engine::CivilDate::from_iso("2030-01-05").unwrap());
        let mut session = ProtocolSession::new(setup, 41).unwrap();
        let mut archive = ArchivePort::open(1, 1).unwrap();
        for _ in 0..2 {
            assert!(session.civil_day_ready().unwrap());
            assert!(!archive.backpressured());
            let update = session.end_civil_day_update().unwrap();
            archive.try_stage(&session, &update).unwrap();
            assert!(archive.backpressured());
            let value = CONSUMER
                .lock()
                .unwrap()
                .as_mut()
                .unwrap()
                .rx
                .try_recv()
                .unwrap();
            assert_eq!(value.key.settled_date, update.boundary.settled_date);
            assert!(archive.backpressured());
            archive.receive(value.key.seq, Ok(())).unwrap();
            assert!(!archive.backpressured());
        }
        market_archive_release().unwrap();
    }
}

#[cfg(test)]
mod archive_encoding_tests {
    use super::encode_body;
    use std::io::Read;

    #[test]
    fn gzip_round_trip_preserves_json_across_buffers() {
        let slot = vec!["跨块成交记录"; 20_000];
        let mut compressed = Vec::new();
        let bytes = encode_body(&mut compressed, &slot).unwrap();
        let mut restored = Vec::new();
        flate2::read::GzDecoder::new(compressed.as_slice())
            .read_to_end(&mut restored)
            .unwrap();
        assert_eq!(restored, serde_json::to_vec(&slot).unwrap());
        assert_eq!(bytes, restored.len() as u64);
    }

    #[test]
    fn failed_gzip_output_cannot_be_acknowledged_as_encoded() {
        let mut short_output = [0u8; 12];
        let error = encode_body(&mut short_output[..], &"日终").unwrap_err();
        assert!(error.is_io());
    }
}
