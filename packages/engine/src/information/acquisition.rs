//! 个人获知登记：`NpcInformationState`——公共曝光与 NPC
//! 本人获取信息分离。
//!
//! 个人获知语义：
//! - 逐公司记录**本人已获取**的报告/公告 id 与获知时点；一次获知只记一次
//!   （重复获知是合法幂等输入：保留首次时点，状态字节不变）。
//! - 公共曝光只改变**发现机会**：[`discovery_candidates`] 把公开索引投影为
//!   候选 id 清单（注意力发现接线消费）；候选**不等于阅读**——只有
//!   `record_acquisition` 显式登记才把内容纳入个人信息集。
//! - 守卫顺序固定：属主一致（跨 NPC 注入/合并拒绝——不存在合并 API）→
//!   公开库存在性 + `observed_at >= published_at`（EarlyRead 透传公开库
//!   查询守卫，无前视）→ 重复幂等。
//! - dev/宿主查看走公开库查询面（`&self` 只读），对个人状态零写入。
//!
//! 获知时点是 civil 瞬间（休市日观察语义：与市场分钟无耦合，
//! 观察由注意力发现接线唤醒）。确定性：纯数据 + 校验，无 RNG/时钟/IO。NPC 身份复用
//! 交易 [`AccountId`]，不建平行身份。
//!
//! 存档不变量（恢复边界独力维护）：每公司条目按 id **严格递增**（二分
//! 查找正确性的前提）且跨公司 id 全局唯一（公开库 id 全局唯一 ⇒ 同 id
//! 挂多公司 = 篡改）。状态不校验 id 是否存在于公开库——跨对象校验在读取
//! 时自然发生（[`crate::information::npc_view`] 透传公开库错误）。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::calendar::CivilInstant;
use crate::company::CompanyId;
use crate::information::{InformationError, PublicLibrary, PublicationId};
use crate::orderbook::AccountId;

/// 个人获知错误（类型化，绝不静默；公开库守卫透传复用，不重复实现）。
#[derive(Debug, thiserror::Error)]
pub enum AcquisitionError {
    /// 公开库查询守卫拒绝（未知 id / 提前读取）。
    #[error("public library rejected the acquisition: {0}")]
    Library(#[from] InformationError),
    /// 个人信息集属主与调用方 NPC 不一致（状态按 NPC 隔离，不可跨人注入）。
    #[error("information state belongs to {state_owner:?}, called for {caller:?}")]
    OwnerMismatch {
        state_owner: AccountId,
        caller: AccountId,
    },
    /// 读取未获知的公布（无前视：公开/候选索引存在 ≠ 本人已读）。
    #[error("npc {npc:?} has not acquired publication {id:?}")]
    NotAcquired { npc: AccountId, id: PublicationId },
    /// 个人获知状态自相矛盾（恢复边界：公司内 id 非严格递增/跨公司重复）。
    #[error("inconsistent acquisition state: {detail}")]
    InconsistentState { detail: String },
}

/// 获知条目种类（登记时由公开库解析定死，读取时不靠猜测）。
#[derive(Copy, Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub enum AcquiredKind {
    Report,
    Announcement,
}

/// 一条获知记录（不可变事实：公布 id + 首次获知时点 + 种类）。
#[derive(Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct AcquisitionRecord {
    pub id: PublicationId,
    pub observed_at: CivilInstant,
    pub kind: AcquiredKind,
}

/// `record_acquisition` 的结果（重复获知幂等，不报错）。
#[derive(Clone, Eq, PartialEq, Debug)]
pub enum AcquisitionOutcome {
    /// 首次获知：按公布所属公司登记。
    Recorded {
        company: CompanyId,
        observed_at: CivilInstant,
    },
    /// 重复获知：保留首次时点，不追加记录（一次获知只记一次）。
    AlreadyAcquired {
        company: CompanyId,
        first_observed_at: CivilInstant,
    },
}

/// 公开库解析结果（公司归属 + 种类；登记与读取共用）。
struct ResolvedPublication {
    company: CompanyId,
    kind: AcquiredKind,
}

/// 解析公布 id：先按报告查（未知再查公告面）；两条守卫（未知 id /
/// observed_at 早于 published_at）全部透传公开库查询守卫，不重复实现。
fn resolve_publication(
    library: &PublicLibrary,
    id: PublicationId,
    as_of: CivilInstant,
) -> Result<ResolvedPublication, InformationError> {
    match library.report(id, as_of) {
        Ok(report) => Ok(ResolvedPublication {
            company: report.company,
            kind: AcquiredKind::Report,
        }),
        Err(InformationError::UnknownPublication { .. }) => {
            let announcement = library.announcement(id, as_of)?;
            Ok(ResolvedPublication {
                company: announcement.company,
                kind: AcquiredKind::Announcement,
            })
        }
        Err(early) => Err(early),
    }
}

/// 已压缩的历史公告水位：该公司的所有 `id <= through` 且属于公告（`Announcement`）的
/// 公开披露均已由该 NPC 获知，不再逐条保留 `AcquisitionRecord` 明细。
#[derive(Clone, Copy, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct CompactedAnnouncements {
    /// 已连续获知的最大公告 `PublicationId`（含）。
    pub through: PublicationId,
    /// 已压缩的公告条数（保持 `acquired_count` / `company_acquired_count` 语义严格一致）。
    pub count: u32,
}

/// NPC 个人信息集：属主单一，逐公司的已获知公布登记（BTreeMap 公司序；
/// 每公司 Vec 按 id 严格递增——恢复边界校验的不变量）。
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct NpcInformationState {
    owner: AccountId,
    // 同一 NPC 的日结、回滚和运行中版本共享获知历史，仅新增记录时分离。
    companies: Arc<BTreeMap<CompanyId, Vec<AcquisitionRecord>>>,
    // 已压缩的历史公告水位（按公司序）；空时共享默认空映射。
    compacted_announcements: Arc<BTreeMap<CompanyId, CompactedAnnouncements>>,
}

/// 存档 DTO（恢复走 [`NpcInformationState::from_parts`] 校验）。
#[derive(Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct NpcInformationStateSave {
    pub owner: AccountId,
    pub companies: BTreeMap<CompanyId, Vec<AcquisitionRecord>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub compacted_announcements: BTreeMap<CompanyId, CompactedAnnouncements>,
}

impl NpcInformationState {
    pub fn new(owner: AccountId) -> Self {
        Self {
            owner,
            companies: Arc::default(),
            compacted_announcements: Arc::default(),
        }
    }

    /// 状态属主（个人信息集按 NPC 隔离）。
    pub fn owner(&self) -> AccountId {
        self.owner
    }

    /// 登记一次获知。守卫顺序固定：属主一致 → 公开库存在 + observed_at ≥
    /// published_at（EarlyRead 透传）→ 重复幂等（保留首次时点，不重记）。
    /// 个人状态只存 id 引用与获知时点，从不克隆报表内容。
    pub fn record_acquisition(
        &mut self,
        npc: AccountId,
        library: &PublicLibrary,
        publication_id: PublicationId,
        observed_at: CivilInstant,
    ) -> Result<AcquisitionOutcome, AcquisitionError> {
        if self.owner != npc {
            return Err(AcquisitionError::OwnerMismatch {
                state_owner: self.owner,
                caller: npc,
            });
        }
        let resolved = resolve_publication(library, publication_id, observed_at)?;
        if resolved.kind == AcquiredKind::Announcement
            && self
                .compacted_announcements
                .get(&resolved.company)
                .is_some_and(|compacted| publication_id <= compacted.through)
        {
            return Ok(AcquisitionOutcome::AlreadyAcquired {
                company: resolved.company,
                first_observed_at: observed_at,
            });
        }
        let records = self.records_for_company(&resolved.company);
        match records.binary_search_by_key(&publication_id, |record| record.id) {
            Ok(index) => Ok(AcquisitionOutcome::AlreadyAcquired {
                company: resolved.company,
                first_observed_at: records[index].observed_at,
            }),
            Err(position) => {
                let records = Arc::make_mut(&mut self.companies)
                    .entry(resolved.company)
                    .or_default();
                records.insert(
                    position,
                    AcquisitionRecord {
                        id: publication_id,
                        observed_at,
                        kind: resolved.kind,
                    },
                );
                Ok(AcquisitionOutcome::Recorded {
                    company: resolved.company,
                    observed_at,
                })
            }
        }
    }

    /// 本人已获知的公布总数（跨公司，含已压缩的历史公告）。
    pub fn acquired_count(&self) -> usize {
        self.companies.values().map(Vec::len).sum::<usize>()
            + self
                .compacted_announcements
                .values()
                .map(|entry| entry.count as usize)
                .sum::<usize>()
    }

    /// 该公司已获知的公布总数（含已压缩的历史公告，供计划复核计数使用）。
    pub fn company_acquired_count(&self, company: &CompanyId) -> usize {
        self.records_for_company(company).len()
            + self
                .compacted_announcements
                .get(company)
                .map_or(0, |entry| entry.count as usize)
    }

    /// 已压缩的历史公告水位映射（按公司序）。
    pub fn compacted_announcements(&self) -> &BTreeMap<CompanyId, CompactedAnnouncements> {
        self.compacted_announcements.as_ref()
    }

    /// 供行政镜像逐条校验重建时注入已通过公开库核验的压缩水位。
    pub(crate) fn with_compacted_announcements(
        mut self,
        compacted: BTreeMap<CompanyId, CompactedAnnouncements>,
    ) -> Self {
        self.compacted_announcements = Arc::new(compacted);
        self
    }

    /// 该公司已获知条目（id 序；无则空切片）。
    pub fn records_for_company(&self, company: &CompanyId) -> &[AcquisitionRecord] {
        self.companies.get(company).map_or(&[], Vec::as_slice)
    }

    /// 判断是否存在可压缩的已连续获知历史公告（只读预检，避免不必要的 COW 克隆）。
    pub fn has_compactable_announcements(
        &self,
        company_announcements: &BTreeMap<CompanyId, Vec<PublicationId>>,
    ) -> bool {
        for (company, records) in self.companies.iter() {
            if !records
                .iter()
                .any(|record| record.kind == AcquiredKind::Announcement)
            {
                continue;
            }
            let Some(all_ids) = company_announcements.get(company) else {
                continue;
            };
            let prev = self.compacted_announcements.get(company).copied();
            let start_idx = match prev {
                Some(entry) => all_ids.partition_point(|id| *id <= entry.through),
                None => 0,
            };
            if let Some(&first_ann_id) = all_ids.get(start_idx) {
                let is_acquired_announcement = records
                    .binary_search_by_key(&first_ann_id, |record| record.id)
                    .ok()
                    .is_some_and(|idx| records[idx].kind == AcquiredKind::Announcement);
                if is_acquired_announcement {
                    return true;
                }
            }
        }
        false
    }

    /// 将该公司已连续获知的历史公告折叠为单条水位，释放逐条 `AcquisitionRecord`。
    /// 财报（`AcquiredKind::Report`）与尚未连续获知的公告完整保留；不改变任何未读语义。
    /// 若状态发生实际压缩则返回 `true`。
    pub fn compact_acquired_announcements(
        &mut self,
        company_announcements: &BTreeMap<CompanyId, Vec<PublicationId>>,
    ) -> bool {
        let mut updates: Vec<(CompanyId, CompactedAnnouncements)> = Vec::new();
        for (company, records) in self.companies.iter() {
            if !records
                .iter()
                .any(|record| record.kind == AcquiredKind::Announcement)
            {
                continue;
            }
            let Some(all_ids) = company_announcements.get(company) else {
                continue;
            };
            let prev = self.compacted_announcements.get(company).copied();
            let start_idx = match prev {
                Some(entry) => all_ids.partition_point(|id| *id <= entry.through),
                None => 0,
            };
            let mut new_through = prev.map(|entry| entry.through);
            let mut added_count: u32 = 0;
            for &ann_id in &all_ids[start_idx..] {
                let is_acquired_announcement = records
                    .binary_search_by_key(&ann_id, |record| record.id)
                    .ok()
                    .is_some_and(|idx| records[idx].kind == AcquiredKind::Announcement);
                if is_acquired_announcement {
                    new_through = Some(ann_id);
                    added_count = added_count.saturating_add(1);
                } else {
                    break;
                }
            }
            if added_count > 0 {
                let through = new_through.expect("added_count > 0 implies through is Some");
                let total_count = prev
                    .map_or(0, |entry| entry.count)
                    .saturating_add(added_count);
                updates.push((
                    *company,
                    CompactedAnnouncements {
                        through,
                        count: total_count,
                    },
                ));
            }
        }
        if updates.is_empty() {
            return false;
        }
        let companies = Arc::make_mut(&mut self.companies);
        let compacted = Arc::make_mut(&mut self.compacted_announcements);
        for (company, entry) in updates {
            if let Some(records) = companies.get_mut(&company) {
                records.retain(|record| {
                    !(record.kind == AcquiredKind::Announcement && record.id <= entry.through)
                });
                if records.is_empty() {
                    companies.remove(&company);
                }
            }
            compacted.insert(company, entry);
        }
        true
    }

    /// 两边均按 PublicationId 递增。逐条求差，允许先读更正、日后再补读原报告。
    pub fn unread_candidates(
        &self,
        library: &PublicLibrary,
        company: &CompanyId,
        as_of: CivilInstant,
    ) -> Vec<PublicationId> {
        let compacted_through = self
            .compacted_announcements
            .get(company)
            .map(|entry| entry.through);
        let mut candidates: Vec<PublicationId> = library
            .reports_for_company(company, as_of)
            .into_iter()
            .map(|report| report.id)
            .collect();
        candidates.extend(
            library
                .announcements_for_company(company, as_of)
                .into_iter()
                .map(|announcement| announcement.id)
                .filter(|id| compacted_through.is_none_or(|through| *id > through)),
        );
        candidates.sort_unstable();
        let mut known = self.records_for_company(company).iter().peekable();
        candidates.retain(|id| {
            while known.peek().is_some_and(|record| record.id < *id) {
                known.next();
            }
            known.peek().is_none_or(|record| record.id != *id)
        });
        candidates
    }

    /// 逐公司迭代（公司序；条目 id 序）——上下文装配/确定性投影用。
    pub fn companies(&self) -> impl Iterator<Item = (&CompanyId, &[AcquisitionRecord])> {
        self.companies
            .iter()
            .map(|(company, records)| (company, records.as_slice()))
    }

    /// 按公布 id 查首次获知时点（id 全局唯一由恢复边界与登记路径保证）。
    pub fn observed_at_of(&self, id: PublicationId) -> Option<CivilInstant> {
        self.record_of(id).map(|record| record.observed_at)
    }

    pub(crate) fn record_of(&self, id: PublicationId) -> Option<&AcquisitionRecord> {
        self.companies.values().find_map(|records| {
            records
                .binary_search_by_key(&id, |record| record.id)
                .ok()
                .map(|index| &records[index])
        })
    }

    /// 恢复边界：公司内 id 严格递增 + 跨公司 id 全局唯一 + 压缩水位自洽。任何失败 ⇒
    /// 状态不产生（PublicLibrary 先例；二分查找前提不容静默破坏）。
    pub fn from_parts(save: NpcInformationStateSave) -> Result<Self, AcquisitionError> {
        let mut seen = BTreeSet::new();
        for (company, records) in &save.companies {
            for pair in records.windows(2) {
                if pair[0].id >= pair[1].id {
                    return Err(AcquisitionError::InconsistentState {
                        detail: format!(
                            "company {company:?} acquisition ids not strictly increasing"
                        ),
                    });
                }
            }
            for record in records {
                if !seen.insert(record.id) {
                    return Err(AcquisitionError::InconsistentState {
                        detail: format!(
                            "publication {:?} claimed by multiple companies",
                            record.id
                        ),
                    });
                }
            }
        }
        for (company, compacted) in &save.compacted_announcements {
            if compacted.count == 0 {
                return Err(AcquisitionError::InconsistentState {
                    detail: format!("company {company:?} compacted announcement count must be > 0"),
                });
            }
            if let Some(records) = save.companies.get(company) {
                if records.iter().any(|record| {
                    record.kind == AcquiredKind::Announcement && record.id <= compacted.through
                }) {
                    return Err(AcquisitionError::InconsistentState {
                        detail: format!(
                            "company {company:?} has live announcement <= compacted watermark {:?}",
                            compacted.through
                        ),
                    });
                }
            }
        }
        Ok(Self {
            owner: save.owner,
            companies: Arc::new(save.companies),
            compacted_announcements: Arc::new(save.compacted_announcements),
        })
    }

    /// 导出存档 DTO（公司序 + id 序——BTreeMap/严格递增 Vec，确定性）。
    pub fn save(&self) -> NpcInformationStateSave {
        NpcInformationStateSave {
            owner: self.owner,
            companies: (*self.companies).clone(),
            compacted_announcements: (*self.compacted_announcements).clone(),
        }
    }
}

impl serde::Serialize for NpcInformationState {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let has_compacted = !self.compacted_announcements.is_empty();
        let mut state = serializer.serialize_struct(
            "NpcInformationStateSave",
            if has_compacted { 3 } else { 2 },
        )?;
        state.serialize_field("owner", &self.owner)?;
        state.serialize_field("companies", self.companies.as_ref())?;
        if has_compacted {
            state.serialize_field(
                "compacted_announcements",
                self.compacted_announcements.as_ref(),
            )?;
        }
        state.end()
    }
}

impl<'de> serde::Deserialize<'de> for NpcInformationState {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let save = NpcInformationStateSave::deserialize(deserializer)?;
        Self::from_parts(save).map_err(serde::de::Error::custom)
    }
}

/// 公共曝光发现面（注意力发现接线消费）：该公司截至 `as_of` 已公布的
/// 全部 id（报告 + 公告，id 序，确定性）。**只列候选，不产生阅读**——是否
/// 真正获知由 `record_acquisition` 显式登记；未登记的候选对
/// [`crate::information::NpcObservationContext`] 不可读（NotAcquired）。
pub fn discovery_candidates(
    library: &PublicLibrary,
    company: &CompanyId,
    as_of: CivilInstant,
) -> Vec<PublicationId> {
    let mut ids: Vec<PublicationId> = library
        .reports_for_company(company, as_of)
        .into_iter()
        .map(|report| report.id)
        .collect();
    ids.extend(
        library
            .announcements_for_company(company, as_of)
            .into_iter()
            .map(|announcement| announcement.id),
    );
    ids.sort_unstable();
    ids
}
