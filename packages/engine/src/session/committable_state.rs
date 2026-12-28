use super::*;

impl CommittableSessionState {
    /// 已知股票按所选模型的 CompanyReadFacts 查发行人；目录外 id 返回 None。
    pub(super) fn issuer_of_stock(&self, id: StockId) -> Option<crate::company::CompanyId> {
        self.stocks.code(id)?;
        Some(
            self.company_spec_of_stock(id)
                .unwrap_or_else(|error| panic!("会话发行人读取失败：{error}"))
                .0,
        )
    }
    pub(super) fn clone_for_shadow(&self) -> Result<Self, StepFatal> {
        let Self {
            setup,
            memberships,
            validated_config,
            stocks,
            rng,
            seed,
            markets,
            accounts,
            history_reads,
            price_history,
            market_minute_closes,
            market_minute_bars,
            retained_market_days,
            candle_book,
            pending_player,
            ingress_receipt_cursors,
            npc_attention,
            retail_experience,
            npc_order_lifecycles,
            last_retail_decisions,
            last_retail_order_events,
            desk_book_mirror,
            runtime_desk_serial_cursors,
            #[cfg(feature = "simulation-diagnostics")]
            npc_decision_traces,
            #[cfg(feature = "simulation-diagnostics")]
            causal,
            attention_scheduler,
            runtime_heap_dirty,
            runtime_resting_snapshot,
            runtime_account_undo: _,
            runtime_account_undo_ids: _,
            runtime_attention_undo: _,
            runtime_attention_undo_ids: _,
            runtime_heap_undo: _,
            runtime_belief_undo: _,
            runtime_belief_undo_ids: _,
            runtime_retail_undo: _,
            runtime_retail_undo_ids: _,
            runtime_receipts_undo: _,
            runtime_receipts_undo_ids: _,
            runtime_history_undo: _,
            runtime_history_undo_ids: _,
            runtime_mirror_undo: _,
            runtime_plans_undo: _,
            runtime_envelope_undo: _,
            runtime_lifecycles_undo: _,
            runtime_retail_diag_undo: _,
            companies,
            report_corrections,
            library,
            disclosures,
            plans,
            urgency_policy,
            belief_participants,
            envelope_ledger,
            retail_projection_seen,
            next_receipt_base,
            personal_trade_confirmations,
            receipt_watermark,
            next_order_id,
            tick,
            day_start_tick,
            day_actual_start_tick,
            pending_day_timing,
            day,
            seq,
            civil_clock,
            runtime_information_authority,
            etf_market_maker,
            etf_custody,
            stabilization_state,
            dynamic_listings,
        } = self;
        let accounts =
            accounts
                .clone_for_shadow()
                .map_err(|error| StepFatal::InvariantViolation {
                    description: error.to_string(),
                    location: "GameSession::clone_for_tick_shadow".to_owned(),
                })?;
        Ok(Self {
            setup: setup.clone(),
            memberships: memberships.clone(),
            validated_config: validated_config.clone(),
            stocks: stocks.clone(),
            rng: rng.clone(),
            seed: *seed,
            markets: markets.clone(),
            accounts,
            history_reads: history_reads.clone(),
            price_history: price_history.clone(),
            market_minute_closes: market_minute_closes.clone(),
            market_minute_bars: market_minute_bars.clone(),
            retained_market_days: retained_market_days.clone(),
            candle_book: candle_book.clone(),
            pending_player: pending_player.clone(),
            ingress_receipt_cursors: ingress_receipt_cursors.clone(),
            npc_attention: npc_attention.clone(),
            retail_experience: retail_experience.clone(),
            npc_order_lifecycles: npc_order_lifecycles.clone(),
            last_retail_decisions: last_retail_decisions.clone(),
            last_retail_order_events: last_retail_order_events.clone(),
            desk_book_mirror: desk_book_mirror.clone(),
            runtime_desk_serial_cursors: runtime_desk_serial_cursors.clone(),
            #[cfg(feature = "simulation-diagnostics")]
            npc_decision_traces: npc_decision_traces.clone(),
            #[cfg(feature = "simulation-diagnostics")]
            causal: causal.clone(),
            attention_scheduler: attention_scheduler.clone(),
            runtime_heap_dirty: *runtime_heap_dirty,
            // Sol 复核阻断 P1-1：在途快照随 shadow 携带（瞬态缓存域——
            // 与 desk_book_mirror/游标同式；envelope 派生唯一现势源，
            // 清空使 shadow 边界的查询/save 读 stale ledger）。
            runtime_resting_snapshot: runtime_resting_snapshot.clone(),
            runtime_account_undo: Vec::new(),
            runtime_account_undo_ids: std::collections::HashSet::new(),
            runtime_attention_undo: Vec::new(),
            runtime_attention_undo_ids: std::collections::HashSet::new(),
            runtime_heap_undo: None,
            runtime_belief_undo: Vec::new(),
            runtime_belief_undo_ids: std::collections::HashSet::new(),
            runtime_retail_undo: Vec::new(),
            runtime_retail_undo_ids: std::collections::HashSet::new(),
            runtime_receipts_undo: Vec::new(),
            runtime_receipts_undo_ids: std::collections::HashSet::new(),
            runtime_history_undo: Vec::new(),
            runtime_history_undo_ids: std::collections::HashSet::new(),
            runtime_mirror_undo: None,
            runtime_plans_undo: None,
            runtime_envelope_undo: None,
            runtime_lifecycles_undo: None,
            runtime_retail_diag_undo: None,
            companies: companies.clone(),
            report_corrections: report_corrections.clone(),
            library: library.clone(),
            disclosures: disclosures.clone(),
            plans: plans.clone(),
            urgency_policy: *urgency_policy,
            belief_participants: belief_participants.clone(),
            envelope_ledger: envelope_ledger.clone(),
            retail_projection_seen: retail_projection_seen.clone(),
            next_receipt_base: *next_receipt_base,
            personal_trade_confirmations: personal_trade_confirmations.clone(),
            receipt_watermark: *receipt_watermark,
            next_order_id: *next_order_id,
            tick: *tick,
            day_start_tick: *day_start_tick,
            day_actual_start_tick: *day_actual_start_tick,
            pending_day_timing: *pending_day_timing,
            day: *day,
            seq: *seq,
            civil_clock: civil_clock.clone(),
            runtime_information_authority: *runtime_information_authority,
            etf_market_maker: etf_market_maker.clone(),
            etf_custody: etf_custody.clone(),
            stabilization_state: stabilization_state.clone(),
            dynamic_listings: dynamic_listings.clone(),
        })
    }

    pub(super) fn commit_from(&mut self, shadow: Self) {
        #[cfg(feature = "verification-harness")]
        let _commit_scope = verify_metrics::Scope::new(
            &verify_metrics::METRICS.commit_from_calls,
            &verify_metrics::METRICS.commit_from_ns,
        );
        let Self {
            setup,
            memberships,
            validated_config,
            stocks,
            rng,
            seed,
            markets,
            accounts,
            history_reads,
            price_history,
            market_minute_closes,
            market_minute_bars,
            retained_market_days,
            candle_book,
            pending_player,
            ingress_receipt_cursors,
            npc_attention,
            retail_experience,
            npc_order_lifecycles,
            last_retail_decisions,
            last_retail_order_events,
            desk_book_mirror,
            runtime_desk_serial_cursors,
            #[cfg(feature = "simulation-diagnostics")]
            npc_decision_traces,
            #[cfg(feature = "simulation-diagnostics")]
            causal,
            attention_scheduler,
            runtime_heap_dirty,
            runtime_resting_snapshot,
            runtime_account_undo: _,
            runtime_account_undo_ids: _,
            runtime_attention_undo: _,
            runtime_attention_undo_ids: _,
            runtime_heap_undo: _,
            runtime_belief_undo: _,
            runtime_belief_undo_ids: _,
            runtime_retail_undo: _,
            runtime_retail_undo_ids: _,
            runtime_receipts_undo: _,
            runtime_receipts_undo_ids: _,
            runtime_history_undo: _,
            runtime_history_undo_ids: _,
            runtime_mirror_undo: _,
            runtime_plans_undo: _,
            runtime_envelope_undo: _,
            runtime_lifecycles_undo: _,
            runtime_retail_diag_undo: _,
            companies,
            report_corrections,
            library,
            disclosures,
            plans,
            belief_participants,
            envelope_ledger,
            retail_projection_seen,
            next_receipt_base,
            personal_trade_confirmations,
            receipt_watermark,
            next_order_id,
            tick,
            day_start_tick,
            day_actual_start_tick,
            pending_day_timing,
            day,
            seq,
            civil_clock,
            runtime_information_authority,
            urgency_policy,
            etf_market_maker,
            etf_custody,
            stabilization_state,
            dynamic_listings,
        } = shadow;
        // 专用析构线程（E7 复活路径）：旧权威值的析构整体移交池外线程，
        // actor 只做字段交接。四个分页容器原先走 rayon 池内 par drop，
        // 池外移交后也不再产生池交互。Copy 字段仍直接赋值。
        self.urgency_policy = urgency_policy;
        defer_swap(&mut self.setup, setup, FieldId::Setup);
        defer_swap(&mut self.memberships, memberships, FieldId::Memberships);
        // 运行时费率快照随 shadow 原样回流（shadow 从权威克隆而来，二者恒相等；
        // 会话外的静默改写在下一 tick 门禁被指纹比对拒绝）。
        defer_swap(
            &mut self.validated_config,
            validated_config,
            FieldId::ValidatedConfig,
        );
        defer_swap(&mut self.stocks, stocks, FieldId::Stocks);
        defer_swap(&mut self.rng, rng, FieldId::Rng);
        self.seed = seed;
        defer_swap(&mut self.markets, markets, FieldId::Markets);
        defer_swap(&mut self.accounts, accounts, FieldId::Accounts);
        defer_swap(
            &mut self.history_reads,
            history_reads,
            FieldId::HistoryReads,
        );
        defer_swap(
            &mut self.price_history,
            price_history,
            FieldId::PriceHistory,
        );
        defer_swap(
            &mut self.market_minute_closes,
            market_minute_closes,
            FieldId::MarketMinuteCloses,
        );
        defer_swap(
            &mut self.market_minute_bars,
            market_minute_bars,
            FieldId::MarketMinuteBars,
        );
        defer_swap(&mut self.candle_book, candle_book, FieldId::CandleBook);
        defer_swap(
            &mut self.pending_player,
            pending_player,
            FieldId::PendingPlayer,
        );
        defer_swap(
            &mut self.ingress_receipt_cursors,
            ingress_receipt_cursors,
            FieldId::IngressReceiptCursors,
        );
        defer_swap(
            &mut self.npc_attention,
            npc_attention,
            FieldId::NpcAttention,
        );
        defer_swap(
            &mut self.retail_experience,
            retail_experience,
            FieldId::RetailExperience,
        );
        defer_swap(
            &mut self.npc_order_lifecycles,
            npc_order_lifecycles,
            FieldId::NpcOrderLifecycles,
        );
        defer_swap(
            &mut self.last_retail_decisions,
            last_retail_decisions,
            FieldId::LastRetailDecisions,
        );
        defer_swap(
            &mut self.last_retail_order_events,
            last_retail_order_events,
            FieldId::LastRetailOrderEvents,
        );
        // Sol 五轮修复：runtime 缓存域交接——desk 簿镜像与序号游标缓存
        // 此前只解构不赋回（shadow 新值被丢弃、authority 保留旧值；
        // runtime step 原地安装不经此边界故未显红——红证
        // sol5th-red-commit.txt：left [5] right [9]）。直接赋值（与
        // seed/tick 先例一致——不扩 FieldId/COMMIT_FIELD_EXPECTED 清单）。
        // 缓存域清单核对（Sol 要求）：undo 槽位（account/attention/heap/
        // belief/retail/history）为逐拍回滚产物、有意丢弃（`: _`）；
        // retail_projection_seen/next_receipt_base 已有交接；镜像+游标
        // 即全部需交接的 runtime 缓存域。
        self.desk_book_mirror = desk_book_mirror;
        self.runtime_desk_serial_cursors = runtime_desk_serial_cursors;
        #[cfg(feature = "simulation-diagnostics")]
        {
            defer_swap(
                &mut self.npc_decision_traces,
                npc_decision_traces,
                FieldId::NpcDecisionTraces,
            );
            defer_swap(&mut self.causal, causal, FieldId::Causal);
        }
        defer_swap(
            &mut self.attention_scheduler,
            attention_scheduler,
            FieldId::AttentionScheduler,
        );
        self.runtime_heap_dirty = runtime_heap_dirty;
        // Sol 复核阻断 P1-1：快照随 shadow 移交（P2-4 起 envelope 派生
        // 唯一现势源——ledger 已停逐拍维护，commit 清空会使后续查询/
        // save 读 stale ledger：新挂单消失/旧单复活）。
        self.runtime_resting_snapshot = runtime_resting_snapshot;
        defer_swap(&mut self.companies, companies, FieldId::Companies);
        defer_swap(
            &mut self.report_corrections,
            report_corrections,
            FieldId::ReportCorrections,
        );
        defer_swap(&mut self.library, library, FieldId::Library);
        defer_swap(&mut self.disclosures, disclosures, FieldId::Disclosures);
        defer_swap(&mut self.plans, plans, FieldId::Plans);
        defer_swap(
            &mut self.belief_participants,
            belief_participants,
            FieldId::BeliefParticipants,
        );
        defer_swap(
            &mut self.envelope_ledger,
            envelope_ledger,
            FieldId::EnvelopeLedger,
        );
        defer_swap(
            &mut self.retail_projection_seen,
            retail_projection_seen,
            FieldId::RetailProjectionSeen,
        );
        self.next_receipt_base = next_receipt_base;
        self.next_order_id = next_order_id;
        // W3 缺陷 1 修复配套：B2 派生域交接——串行安装（分钟桶聚合/
        // receipts 入账/retained 冻结）写在 candidate（tick shadow），
        // commit 边界此前只解构不赋回（runtime step 原地安装不经此边界
        // 故未显红——Sol 五轮 desk_book_mirror 同款形态）。直接赋值
        // （先例同上：不扩 FieldId/COMMIT_FIELD_EXPECTED 清单；桶
        // market_minute_bars 已有 defer_swap）。undo 槽位仍有意丢弃。
        self.personal_trade_confirmations = personal_trade_confirmations;
        self.receipt_watermark = receipt_watermark;
        self.retained_market_days = retained_market_days;
        self.tick = tick;
        self.day_start_tick = day_start_tick;
        self.day_actual_start_tick = day_actual_start_tick;
        self.pending_day_timing = pending_day_timing;
        self.day = day;
        self.seq = seq;
        defer_swap(&mut self.civil_clock, civil_clock, FieldId::CivilClock);
        // Sol 六审段 1.3：运行时权威标志随 shadow 交接（Copy 直赋——
        // 与 seed/tick 先例同式，不扩 FieldId/COMMIT_FIELD_EXPECTED）。
        self.runtime_information_authority = runtime_information_authority;
        self.etf_market_maker = etf_market_maker;
        self.etf_custody = etf_custody;
        self.stabilization_state = stabilization_state;
        self.dynamic_listings = dynamic_listings;
    }
}
