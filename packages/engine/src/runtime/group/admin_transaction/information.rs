use super::*;
use crate::runtime::protocol::{
    InformationPrepareError, InformationPreparePayload, PreparedInformationResult,
};
use crate::runtime::world::BeliefParticipantSnapshot;
use crate::StockId;

/// 私有候选尚未安装；before image 连 dirty 与引用一并保留，以限定 abort 作用域。
pub(super) struct PendingInformation {
    archive_terminal_plans: bool,
    pub prepared: PreparedInformationResult,
    before: Vec<(LocalIdx, BeliefParticipantSnapshot, bool)>,
    pending_dirty: Vec<LocalIdx>,
    library: Arc<crate::information::PublicLibrary>,
    facts: Option<Arc<crate::company::CompanyReadFacts>>,
    observed_through: Option<crate::calendar::CivilInstant>,
    signature: Option<InformationObservationSignature>,
    prepared_signature: Option<InformationObservationSignature>,
}

impl PendingInformation {
    pub(super) fn mirror_domains(&self) -> crate::runtime::source::MirrorDomains {
        let material_changed = self.library.as_ref() != self.prepared.library.as_ref()
            || self.facts.as_deref() != Some(self.prepared.current_facts.as_ref());
        let through_changed = self.prepared.observed_through.is_some()
            && self.prepared.observed_through != self.observed_through;
        let personal_changed = self.before.iter().zip(&self.prepared.personals).any(
            |((before_local, before, _), (local, _, after))| {
                before_local != local || before != after
            },
        );
        crate::runtime::source::MirrorDomains {
            personal_full: material_changed || through_changed || personal_changed,
            ..Default::default()
        }
    }
}
impl GroupState {
    fn information_error(&self, error: InformationPrepareError) -> RuntimeError {
        RuntimeError::InformationPrepare {
            group: self.group,
            error,
        }
    }
    pub(super) fn prepare_information(
        &self,
        payload: &InformationPreparePayload,
        proof: Option<&crate::runtime::world::AuthenticatedInformationClock>,
        accounts: &BTreeMap<LocalIdx, GroupAccount>,
    ) -> Result<PendingInformation, RuntimeError> {
        let reject = |error| self.information_error(error);
        if payload.observation.is_some() != proof.is_some() {
            return Err(reject(InformationPrepareError::Identity {
                detail: "INFO 观察作用域与 World 证明作用域不同".to_owned(),
            }));
        }
        let mut personals = Vec::new();
        let mut before = Vec::new();
        let mut prepared_signature = None;
        if let Some(point) = &payload.observation {
            if self
                .information_observed_through
                .is_some_and(|prior| point.through < prior)
            {
                return Err(reject(InformationPrepareError::ObservationOrder));
            }
            if point.company_facts != payload.current_facts {
                return Err(reject(InformationPrepareError::ObservationFactsMismatch));
            }
            if point.market.tick != self.cur_tick {
                return Err(reject(InformationPrepareError::MarketTickMismatch {
                    expected: self.cur_tick,
                    actual: point.market.tick,
                }));
            }
            let projection = self.root_projection.as_ref().ok_or_else(|| {
                reject(InformationPrepareError::Identity {
                    detail: "信息观察缺少名册投影".into(),
                })
            })?;
            if self
                .accounts
                .iter()
                .any(|account| account.shares.len() != projection.catalog.len())
            {
                return Err(reject(InformationPrepareError::Identity {
                    detail: "组资产股票拓扑与构造期目录不同".into(),
                }));
            }
            // 完整拓扑来自构造期目录，不允许 payload 用删键自证完整性。
            let mut issuers = BTreeMap::new();
            let mut specs = BTreeMap::new();
            for (stock, _) in projection.catalog.iter() {
                let company = point
                    .company_facts
                    .issuer_of_stock(stock)
                    .map_err(|e| reject(e.into()))?;
                let spec = point
                    .company_facts
                    .company_spec(&company)
                    .map_err(|e| reject(e.into()))?;
                issuers.insert(stock, company);
                specs.insert(company, spec);
                if !point.as_of_anchors.contains_key(&stock) {
                    return Err(reject(InformationPrepareError::MissingInformationAnchor {
                        stock,
                    }));
                }
                if !point.market.stocks.contains_key(&stock) {
                    return Err(reject(InformationPrepareError::MissingMarket { stock }));
                }
            }
            let proof = proof.ok_or_else(|| {
                reject(InformationPrepareError::Identity {
                    detail: "INFO 缺少 World 认证证明".to_owned(),
                })
            })?;
            self.validate_information_clock(proof)?;
            if proof.through() != point.through
                || proof.anchors() != &point.as_of_anchors
                || !proof.clock().same_source(&point.clock)
            {
                return Err(reject(InformationPrepareError::Identity {
                    detail: "INFO 原始观察与 World 认证证明绑定不同".to_owned(),
                }));
            }
            let mut observers = Vec::new();
            for local in 0..self.accounts.len() {
                let slot = self.belief_states.get(local).and_then(Option::as_ref);
                let owner = projection
                    .account_ids
                    .get(self.roster_offset + local)
                    .copied();
                // 尾部 padding 不是真实账户；已有个人行却无 owner 仍须拒绝。
                if owner.is_none() && slot.is_none() {
                    continue;
                }
                let required = projection
                    .chain_params
                    .get(self.roster_offset + local)
                    .is_some_and(Option::is_some)
                    || self.decision.as_ref().is_some_and(|(profiles, _)| {
                        profiles
                            .get(local)
                            .is_some_and(|profile| profile.retail_style.is_some())
                    });
                let Some(snapshot) = slot else {
                    if required {
                        return Err(reject(InformationPrepareError::Identity {
                            detail: format!("NPC local={local} 缺少个人态"),
                        }));
                    }
                    continue;
                };
                let owner = owner.ok_or_else(|| {
                    reject(InformationPrepareError::Identity {
                        detail: format!("local={local} 无名册 AccountId"),
                    })
                })?;
                if snapshot.information.owner() != owner || snapshot.belief.npc() != owner {
                    return Err(reject(InformationPrepareError::Identity {
                        detail: format!("local={local}, AccountId={owner:?} 与个人态属主不同"),
                    }));
                }
                let account = accounts
                    .get(&(local as LocalIdx))
                    .unwrap_or(self.accounts[local].as_ref());
                let mut protected: std::collections::BTreeSet<StockId> = account
                    .shares
                    .iter()
                    .zip(&account.pending_sell_qty)
                    .enumerate()
                    .filter(|(_, (&shares, &pending))| shares > 0 || pending > 0)
                    .map(|(stock, _)| StockId(stock as u32))
                    .collect();
                protected.extend(self.plan_book.active_investor_codes(owner).copied());
                let mut codes = protected.clone();
                codes.extend(snapshot.watchlist.stocks.keys().copied());
                for stock in &codes {
                    if !issuers.contains_key(stock) {
                        return Err(reject(InformationPrepareError::Identity {
                            detail: format!("local={local} 的关注股票不在 live 目录：{stock:?}"),
                        }));
                    }
                }
                snapshot
                    .belief
                    .validate_information_anchors(|stock| point.as_of_anchors.get(&stock).copied())
                    .map_err(|error| {
                        reject(InformationPrepareError::Revaluation {
                            account: owner,
                            detail: error.to_string(),
                        })
                    })?;
                observers.push((local, owner, snapshot, codes, protected));
            }
            // 完整目录与全部真实 owner/codes 已验证后，才允许同签名跳过本人计算。
            let signature = InformationObservationSignature {
                through: point.through,
                library: Arc::clone(&payload.library),
                facts: Arc::clone(&point.company_facts),
                market: Arc::clone(&point.market),
                anchors: point.as_of_anchors.clone(),
                owners_and_codes: observers
                    .iter()
                    .map(|(local, owner, _, codes, _)| {
                        (*local as LocalIdx, (*owner, codes.clone()))
                    })
                    .collect(),
            };
            let observe = self.information_signature.as_ref() != Some(&signature);
            for (local, owner, snapshot, codes, protected) in observers {
                let result = if observe && snapshot.attention.information_check_due(point.through) {
                    let as_of_anchor = |stock| point.as_of_anchors.get(&stock).copied();
                    let issuer_of_stock = |stock| issuers.get(&stock).copied();
                    let company_spec =
                        |company: &crate::company::CompanyId| specs.get(company).copied();
                    crate::session::notices::deliver_information_for_npc(
                        crate::session::notices::InformationDeliveryContext {
                            id: owner,
                            now: point.through,
                            as_of_anchor: &as_of_anchor,
                            codes,
                            issuer_of_stock: &issuer_of_stock,
                            company_spec: &company_spec,
                            library: &payload.library,
                            market: &point.market,
                        },
                        crate::session::notices::InformationDeliveryState {
                            attention: &snapshot.attention,
                            information: &snapshot.information,
                            belief: &snapshot.belief,
                        },
                    )
                    .map_err(|e| {
                        reject(InformationPrepareError::Revaluation {
                            account: owner,
                            detail: e.to_string(),
                        })
                    })?
                } else {
                    None
                };
                let over_limit = |keys: &mut dyn Iterator<Item = &StockId>| {
                    keys.filter(|stock| !protected.contains(stock))
                        .take(crate::MAX_UNHELD_WATCHLIST_STOCKS + 1)
                        .count()
                        > crate::MAX_UNHELD_WATCHLIST_STOCKS
                };
                let needs_prune = point.memory_retention
                    != crate::runtime::protocol::InformationMemoryRetention::Preserve
                    && (over_limit(&mut snapshot.watchlist.stocks.keys())
                        || over_limit(&mut snapshot.price_memory.stocks.keys()));
                let ended_holdings: Vec<_> = accounts
                    .get(&(local as LocalIdx))
                    .map(|account| {
                        account
                            .shares
                            .iter()
                            .zip(&account.pending_sell_qty)
                            .enumerate()
                            .filter_map(|(stock, (&shares, &pending))| {
                                let original = &self.accounts[local];
                                (shares == 0
                                    && pending == 0
                                    && (original.shares[stock] > 0
                                        || original.pending_sell_qty[stock] > 0))
                                    .then_some(StockId(stock as u32))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if result.is_none()
                    && !needs_prune
                    && ended_holdings.is_empty()
                    && payload.price_unit_changes.is_empty()
                {
                    continue;
                }
                let observed = result.is_some();
                let mut next = match result {
                    Some((_, information, belief, attention)) => BeliefParticipantSnapshot {
                        information,
                        belief,
                        attention,
                        watchlist: snapshot.watchlist.clone(),
                        price_memory: snapshot.price_memory.clone(),
                        history_reads: snapshot.history_reads.clone(),
                        retail_experience: snapshot.retail_experience.clone(),
                    },
                    None => snapshot.clone(),
                };
                for change in &payload.price_unit_changes {
                    let code = StockId(u32::from(change.stock));
                    let reject_price = |error: crate::experience::ExperienceError| {
                        reject(InformationPrepareError::Revaluation {
                            account: owner,
                            detail: error.to_string(),
                        })
                    };
                    let numerator = u64::try_from(change.reference_price).map_err(|_| {
                        reject(InformationPrepareError::Identity {
                            detail: "个人价格单位转换的新价格非正".into(),
                        })
                    })?;
                    let denominator = u64::try_from(change.expected_last_close).map_err(|_| {
                        reject(InformationPrepareError::Identity {
                            detail: "个人价格单位转换的旧价格非正".into(),
                        })
                    })?;
                    if numerator == 0 || denominator == 0 || !issuers.contains_key(&code) {
                        return Err(reject(InformationPrepareError::Identity {
                            detail: "个人价格单位转换证券或比例无效".into(),
                        }));
                    }
                    next.price_memory
                        .reanchor_prices(&code, numerator, denominator)
                        .map_err(reject_price)?;
                    next.belief
                        .experience_mut()
                        .reanchor_holding_prices(&code, numerator, denominator)
                        .map_err(reject_price)?;
                    if let Some(retail) = &mut next.retail_experience {
                        retail
                            .reanchor_holding_prices(&code, numerator, denominator)
                            .map_err(reject_price)?;
                    }
                }
                for stock in &ended_holdings {
                    if let Some(retail) = &mut next.retail_experience {
                        retail.end_holding_after_share_reduction(stock);
                    } else if next.belief.institution_policy().is_some() {
                        next.belief.experience_mut().clear_stale_institutional_holding(stock);
                    }
                }
                if needs_prune {
                    // 先用原订阅获知；不 due 或同签名也必须执行日终裁剪，不改历史读取账。
                    next.watchlist.prune(&protected);
                    next.price_memory.prune(&protected);
                }
                if observed || &next != snapshot {
                    let dirty = *self.belief_dirty.get(local).ok_or_else(|| {
                        reject(InformationPrepareError::Identity {
                            detail: format!("local={local} 缺少 dirty 槽"),
                        })
                    })?;
                    before.push((local as LocalIdx, snapshot.clone(), dirty));
                    personals.push((local as LocalIdx, owner, next));
                }
            }
            prepared_signature = Some(signature);
        }
        Ok(PendingInformation {
            archive_terminal_plans: payload.observation.as_ref().is_some_and(|point| {
                point.memory_retention == crate::runtime::protocol::InformationMemoryRetention::CivilDayEndWithPlanArchive
            }),
            prepared: PreparedInformationResult {
                personals,
                observed_through: payload.observation.as_ref().map(|p| p.through),
                library: Arc::clone(&payload.library),
                current_facts: Arc::clone(&payload.current_facts),
            },
            before,
            pending_dirty: self.belief_pending_dirty.clone(),
            library: Arc::clone(&self.library),
            facts: self.current_company_facts.clone(),
            observed_through: self.information_observed_through,
            signature: self.information_signature.clone(),
            prepared_signature,
        })
    }
    pub(super) fn commit_information(&mut self, pending: PendingInformation) {
        // prepare 已冻结同版本 SaveSlot。只有提交才移动热簿边界，abort 仍保留原簿。
        if pending.archive_terminal_plans {
            self.plan_book.retire_archived_plans();
            self.plan_book_dirty = true;
        }
        for (local, _, snapshot) in pending.prepared.personals {
            self.belief_states[local as usize] = Some(snapshot);
            self.belief_dirty[local as usize] = true;
        }
        if pending.prepared.observed_through.is_some() {
            self.information_observed_through = pending.prepared.observed_through;
            self.information_signature = pending.prepared_signature;
        }
        self.library = pending.prepared.library;
        self.current_company_facts = Some(pending.prepared.current_facts);
        if pending.archive_terminal_plans {
            // 与 ProtocolSession::end_civil_day_update 使用完全相同的确定性压缩规则，
            // 防止 20000+ NPC 的历史公告逐条累积导致 WASM 2GiB 共享线性内存 OOM。
            let company_announcements = self.library.all_company_announcement_ids();
            for slot in &mut self.belief_states {
                if let Some(snapshot) = slot.as_mut() {
                    snapshot
                        .information
                        .compact_acquired_announcements(&company_announcements);
                }
            }
        }
    }
    pub(super) fn abort_information(&mut self, pending: PendingInformation) {
        for (local, snapshot, dirty) in pending.before {
            self.belief_states[local as usize] = Some(snapshot);
            self.belief_dirty[local as usize] = dirty;
        }
        self.belief_pending_dirty = pending.pending_dirty;
        self.library = pending.library;
        self.current_company_facts = pending.facts;
        self.information_observed_through = pending.observed_through;
        self.information_signature = pending.signature;
    }
}
