#[test]
fn assessment_debug_rejects_retail_and_accepts_institutions() {
    let mut setup = crate::session::npc_working_quote_tests::retail_quote_setup();
    setup.npcs.inst_count = 1;
    let session = GameSession::new(setup, 42).unwrap();
    let stock = StockId(0);
    assert!(session
        .assessment_debug(AccountId(2), &stock)
        .unwrap()
        .is_some());
    let error = session.assessment_debug(AccountId(1), &stock).unwrap_err();
    assert!(
        error.contains("机构") && error.contains("AccountId(1)"),
        "{error}"
    );
}

include!("company_source_tests.rs");
#[cfg(all(test, feature = "simulation-diagnostics", libos_native))]
include!("runtime_trace_tests.rs");
#[cfg(all(test, feature = "simulation-diagnostics", libos_native))]
include!("runtime_causal_tests.rs");
#[cfg(all(test, feature = "simulation-diagnostics", libos_native))]
include!("runtime_other_npc_causal_tests.rs");
use crate::session::plan_continuation_domain::PlanContinuationDomain;

#[cfg(feature = "simulation-diagnostics")]
#[test]
fn trace_links_a_real_cancellation_and_its_plan_transition() {
    let mut session = seeded_buy_plan_with_child();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let plans = session.state.plans.clone();
    session.record_npc_decision_trace(account, &[], &BTreeSet::from([code]), &plans, &[]);
    let events = drive_once(&mut session, &reversal_assessment(-8_000));
    let canceled: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Event::OrderCanceled {
                account: owner, id, ..
            } if *owner == account => Some(*id),
            _ => None,
        })
        .collect();
    assert!(!canceled.is_empty());
    let trace = session
        .state
        .npc_decision_traces
        .records(account)
        .unwrap()
        .back()
        .unwrap();
    assert!(canceled.iter().all(|order| trace.order_ids.contains(order)));
    assert!(!trace.plan_changes.is_empty());
}

#[cfg(feature = "simulation-diagnostics")]
#[test]
fn production_root_trace_links_actual_public_step_orders() {
    let (session, events) = seeded_buy_plan_with_child_events();
    let account = AccountId(1);
    let accepted: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Event::OrderAccepted {
                account: owner, id, ..
            } if *owner == account => Some(*id),
            _ => None,
        })
        .collect();
    assert!(!accepted.is_empty());
    let records = session.state.npc_decision_traces.records(account).unwrap();
    assert!(accepted
        .iter()
        .all(|order| records.iter().any(|trace| trace.order_ids.contains(order))));
    assert!(records.iter().any(|trace| !trace.plan_changes.is_empty()));
}

#[test]
fn first_personal_root_uses_latest_known_interim_with_annual_basis() {
    let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
    setup.start_date = crate::CivilDate::from_iso("2030-09-02").unwrap();
    let mut session = GameSession::new(setup, 42).unwrap();
    let account = AccountId(1);
    observe_account_root_for_latch(&mut session, account);
    let code = session
        .stock_id(&session.state.setup.stocks[0].code.0)
        .unwrap();
    let participant = &session.state.belief_participants[&account];
    let entry = participant.belief().entry(&code).unwrap();
    assert_eq!(entry.used_report_ids.len(), 2);
    let now = session.chain_observation_instant();
    let annual = session
        .state
        .library
        .report(entry.used_report_ids[0], now)
        .unwrap();
    let interim = session
        .state
        .library
        .report(entry.used_report_ids[1], now)
        .unwrap();
    assert_eq!(
        annual.reports.kind,
        crate::accounting::reports::ReportKind::Annual
    );
    assert_eq!(
        interim.reports.kind,
        crate::accounting::reports::ReportKind::HalfYear
    );
    assert!(entry.used_report_ids.iter().all(|id| participant
        .information()
        .records_for_company(&annual.company)
        .iter()
        .any(|record| record.id == *id)));
    let frozen = entry.clone();
    observe_account_root_for_latch(&mut session, account);
    assert_eq!(
        session.state.belief_participants[&account]
            .belief()
            .entry(&code)
            .unwrap(),
        &frozen
    );
}

#[test]
fn personal_root_prefers_known_consolidated_before_standalone_version_sequence() {
    assert_personal_scope_priority(false);
}

#[test]
fn retail_observation_prefers_known_consolidated_before_standalone_version_sequence() {
    assert_personal_scope_priority(true);
}

fn assert_personal_scope_priority(retail: bool) {
    let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
    setup.start_date = crate::CivilDate::from_iso("2030-04-10").unwrap();
    if retail {
        setup.npcs.retail_count = 1;
        setup.npcs.inst_count = 0;
    }
    let mut session = GameSession::new(setup, 42).unwrap();
    let account = AccountId(1);
    let now = session.chain_observation_instant();
    if retail {
        // 同一时点两次观察都须获知新材料，才能检验已知报告的 scope 优先级。
        session
            .state
            .npc_attention
            .get_mut(&account)
            .unwrap()
            .information_cadence = crate::session::NpcInformationCadence::Immediate;
    }
    let mut library = session.state.library.save();
    let standalone = library
        .reports
        .iter()
        .filter(|report| report.reports.kind == crate::accounting::reports::ReportKind::Annual)
        .max_by_key(|report| crate::strategy::own_known_report_priority(report))
        .unwrap()
        .clone();
    let group_id = PublicationId::new(library.next_seq);
    library.next_seq += 1;
    let mut group = standalone.clone();
    group.id = group_id;
    group.reports.scope = crate::accounting::consolidation::ScopeId::Consolidated(
        crate::accounting::consolidation::MemberId(group.company.0),
    );
    group.reports.income.net_income_to_parent =
        Some(group.reports.income.cumulative.net_income);
    // 年报 report_period 与 cumulative 同窗口，归母口径须同步补齐才能通过合并校验。
    group.reports.income.report_period_net_income_to_parent =
        Some(group.reports.income.cumulative.net_income);
    // 合并归母权益事件尚不支持，ROE 必须与 generate_report_set 的 Unsupported 产物同构。
    let reason =
        crate::accounting::reports::ReportRoeUnavailable::ConsolidatedAttributionFactsUnavailable;
    let unavailable = crate::accounting::reports::ReportRoeValue::Unavailable { reason };
    group.reports.roe = crate::accounting::reports::ReportRoe {
        basis: crate::accounting::reports::ReportRoeBasis::Unsupported { reason },
        ordinary_roe: unavailable.clone(),
        adjusted_roe: unavailable.clone(),
        weighted_average_parent_equity_cents: unavailable.clone(),
        non_recurring: crate::accounting::reports::ReportRoeNonRecurring::Unavailable {
            reason,
        },
        equity_events: crate::accounting::reports::ReportRoeEquityEventBreakdown {
            attributable_to_parent:
                crate::accounting::reports::ReportRoeEquityEventListing::Unavailable { reason },
            minority_interest:
                crate::accounting::reports::ReportRoeEquityEventListing::Unavailable { reason },
        },
    };
    group.reports.income.minority_net_income = Some(crate::accounting::AccountingAmount::ZERO);
    group.reports.equity.opening_minority = Some(crate::accounting::AccountingAmount::ZERO);
    group.reports.equity.minority_net_income = Some(crate::accounting::AccountingAmount::ZERO);
    group.reports.equity.closing_minority = Some(crate::accounting::AccountingAmount::ZERO);
    group.reports.balance_sheet.equity_lines.push((
        crate::accounting::reports::BsLine::MinorityEquity,
        crate::accounting::AccountingAmount::ZERO,
    ));
    library.reports.push(group);
    session.state.library =
        std::sync::Arc::new(crate::information::PublicLibrary::from_parts(library).unwrap());
    let market = session.build_market_view();
    let mut own = crate::information::NpcInformationState::new(account);
    own.record_acquisition(account, &session.state.library, standalone.id, now)
        .unwrap();
    let ctx =
        NpcObservationContext::new(account, &own, &session.state.library, &market).unwrap();
    assert_eq!(
        crate::strategy::preferred_own_report(&ctx, &standalone.company).unwrap(),
        Some(standalone.id)
    );
    if retail {
        session
            .capture_retail_analysis(&[account], &market)
            .unwrap();
    } else {
        observe_account_root_for_latch(&mut session, account);
    }
    let code = session
        .stock_id(&session.state.setup.stocks[0].code.0)
        .unwrap();
    let before = session.state.belief_participants[&account]
        .belief()
        .entry(&code)
        .unwrap()
        .clone();
    assert_eq!(before.used_report_ids, vec![group_id]);
    let mut library = session.state.library.save();
    let mut corrected = standalone.clone();
    corrected.id = PublicationId::new(library.next_seq);
    library.next_seq += 1;
    corrected.supersedes = Some(standalone.id);
    corrected.origin = crate::information::PublicationOrigin::Correction;
    corrected.reports.version.sequence = 2;
    corrected.reports.version.supersedes = Some(1);
    corrected.reports.version.kind = crate::accounting::reports::VersionKind::Correction {
        reason: "合成 scope 选择 fixture".to_owned(),
    };
    let date = session.civil_date().prev().unwrap();
    corrected.approved_at = crate::calendar::CivilInstant::from_hms(date, 8, 0, 0).unwrap();
    corrected.published_at = crate::calendar::CivilInstant::from_hms(date, 18, 0, 0).unwrap();
    let correction_id = corrected.id;
    library.reports.push(corrected);
    session.state.library =
        std::sync::Arc::new(crate::information::PublicLibrary::from_parts(library).unwrap());
    if retail {
        session
            .capture_retail_analysis(&[account], &market)
            .unwrap();
        assert_eq!(
            session.state.belief_participants[&account]
                .information()
                .observed_at_of(correction_id),
            Some(now),
            "本人必须确已获知单体更正，才有同一期间合并与单体的比较"
        );
    } else {
        observe_account_root_for_latch(&mut session, account);
    }
    assert_eq!(
        session.state.belief_participants[&account]
            .belief()
            .entry(&code)
            .unwrap(),
        &before
    );
}

#[test]
fn own_existing_plan_budget_precedes_a_new_opportunity() {
    let mut session = GameSession::new(
        crate::session::npc_working_quote_tests::two_stock_quote_setup(),
        42,
    )
    .unwrap();
    let account = AccountId(1);
    let codes: Vec<_> = session.state.markets.keys().cloned().collect();
    let new = open_account_latch_plan(&mut session, account, codes[0], Side::Buy);
    let existing = open_account_latch_plan(&mut session, account, codes[1], Side::Buy);
    let reserve = buy_order_reservation(
        &session.state.setup.config,
        session.state.markets[&codes[1]].up_stop().unwrap(),
        100,
        Money::ZERO,
    )
    .unwrap();
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_cash(reserve);
    let market = session.build_market_view();
    let cursor = session
        .prepare_classified_plan_quotes_for_account(
            account,
            &market,
            &session.state.plans,
            &BTreeSet::from([existing]),
        )
        .unwrap();
    let grants = &cursor.grants.unwrap().grants;
    assert_eq!(grants[0].plan_id, existing);
    assert_eq!(grants[1].plan_id, new);
    assert_eq!(grants[0].allocated_cash, reserve);
    assert_eq!(grants[0].constraint, None);
    assert_eq!(grants[1].allocated_cash, Money::ZERO);
    assert_eq!(
        grants[1].constraint,
        Some(crate::plans::AllocationConstraint::InsufficientAvailableCash)
    );
}

fn personal_memory_boundary_session() -> (GameSession, Vec<StockId>) {
    let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
    let template = setup.stocks[0].clone();
    setup.stocks = (0..9)
        .map(|index| {
            let mut stock = template.clone();
            stock.code = StockCode(format!("600{index:03}"));
            stock
        })
        .collect();
    let mut session = GameSession::new(setup, 42).unwrap();
    let account = AccountId(1);
    let codes: Vec<_> = session.state.markets.keys().cloned().collect();
    for code in codes.iter().take(9) {
        let price = session.state.markets[code].last_price();
        let participant = session.state.belief_participants.get_mut(&account).unwrap();
        participant
            .price_memory_mut()
            .observe_price(code, price, 0)
            .unwrap();
    }
    (session, codes)
}

#[test]
fn restore_rejects_nine_unprotected_price_memories() {
    let (session, _) = personal_memory_boundary_session();
    let excessive = session.save().unwrap();
    let error = GameSession::restore(&excessive)
        .err()
        .expect("nine unprotected memories must fail");
    // fault2121：价格记忆超 held+8 驱逐界。
    assert!(matches!(
        &error,
        SessionError::InvalidSave(fault) if fault.code == 2121
    ));
}

#[test]
fn restore_rejects_nine_unprotected_watchlist_entries() {
    let (session, codes) = personal_memory_boundary_session();
    let account = AccountId(1);
    let mut watched = session.save().unwrap();
    watched
        .price_memories
        .get_mut(&account)
        .unwrap()
        .stocks
        .clear();
    for code in &codes {
        watched
            .watchlists
            .get_mut(&account)
            .unwrap()
            .record_attention(code, 0, 0)
            .unwrap();
    }
    // fault2119：关注表超 held+8 驱逐界。
    assert!(matches!(
        GameSession::restore(&watched).err().unwrap(),
        SessionError::InvalidSave(fault) if fault.code == 2119
    ));
}

#[test]
fn save_validation_accepts_eight_unprotected_price_memories() {
    let (session, codes) = personal_memory_boundary_session();
    let account = AccountId(1);
    let mut eight = session.save().unwrap();
    eight
        .price_memories
        .get_mut(&account)
        .unwrap()
        .stocks
        .remove(&codes[0]);
    assert!(crate::session::persistence::validate_save_slot(&eight).is_ok());
}

#[test]
fn save_validation_protects_active_plan_memory_outside_the_eight_limit() {
    let (mut session, codes) = personal_memory_boundary_session();
    let account = AccountId(1);
    let protected = codes[0];
    open_account_latch_plan(&mut session, account, protected, Side::Buy);
    let valid = session.save().unwrap();
    crate::session::persistence::validate_save_slot(&valid).unwrap();
    assert_eq!(valid.price_memories[&account].stock_count(), 9);
    assert!(valid
        .plans
        .active_investor_plan(account, &protected)
        .is_some());
}

#[test]
fn completed_sell_prunes_memory_before_quiet_point_save_validation() {
    let (mut session, codes) = personal_memory_boundary_session();
    let account = AccountId(1);
    let code = codes[0];
    let price = session.state.markets[&code].last_price();
    session
        .fixture_account_mut(&account)
        .unwrap()
        .grant_position(code, 100, price)
        .unwrap();
    let moment = crate::experience::ExperienceMoment {
        civil_date: session.civil_date(),
        market_minute: session.current_market_minute(),
        trading_day: u64::from(session.state.day),
    };
    session
        .state
        .belief_participants
        .get_mut(&account)
        .unwrap()
        .belief_mut()
        .experience_mut()
        .initialize_institutional_holding_dated(&code, Some(price), price, moment)
        .unwrap();
    session.state.attention_scheduler.clear();
    session
        .state
        .npc_attention
        .get_mut(&account)
        .unwrap()
        .next_attention_candidate_tick = 100;
    session.state.attention_scheduler.enqueue(100, account);
    session.seed_order_for_test(
        account,
        Intent::PlaceLimit {
            code,
            side: Side::Sell,
            price: LimitPrice::Fixed(price),
            qty: 100,
        },
        &mut Vec::new(),
    );
    let seller_cash = session.state.accounts[&account].cash();
    let buyer_cash = session.state.accounts[&AccountId(0)].cash();
    let gross = price.mul_shares(100).unwrap();
    let config = &session.state.setup.config;
    let seller_net = gross
        .sub(config.commission(gross).unwrap())
        .unwrap()
        .sub(config.stamp_tax(gross).unwrap())
        .unwrap()
        .sub(config.transfer_fee(gross).unwrap())
        .unwrap();
    let buyer_total = buy_order_reservation(config, price, 100, Money::ZERO).unwrap();
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(price),
                qty: 100,
            },
        )
        .unwrap();
    let events = session.step().unwrap();
    assert!(events.iter().any(|event| matches!(
        event,
        Event::Trade {
            maker: AccountId(1),
            taker: AccountId(0),
            qty: 100,
            ..
        }
    )));
    assert!(!session.state.accounts[&account]
        .positions()
        .contains_key(&code));
    assert_eq!(
        session.state.accounts[&AccountId(0)].positions()[&code].qty(),
        100
    );
    assert_eq!(session.state.accounts[&AccountId(0)].sellable_qty(&code), 0);
    assert_eq!(
        session.state.accounts[&account].cash(),
        seller_cash.add(seller_net).unwrap()
    );
    assert_eq!(
        session.state.accounts[&AccountId(0)].cash(),
        buyer_cash.sub(buyer_total).unwrap()
    );
    assert_eq!(
        session.state.belief_participants[&account]
            .price_memory()
            .stock_count(),
        8
    );
    crate::session::persistence::validate_save_slot(&session.save().unwrap()).unwrap();
}
#[test]
fn faded_belief_is_not_a_candidate_without_attention_holding_or_plan() {
    let mut session = probe_session();
    let account = AccountId(1);
    observe_account_root_for_latch(&mut session, account);
    let participant = &session.state.belief_participants[&account];
    assert!(participant.belief().entry_stocks().next().is_some());
    let candidates = root_candidate_codes(
        account,
        &BTreeSet::new(),
        &crate::experience::PersonalWatchlist::new(),
        &session.state.plans,
        None,
    );
    assert!(candidates.is_empty());
}

#[test]
fn faded_stock_root_preserves_old_knowledge_without_acquiring_new_material() {
    let mut session = GameSession::new(
        crate::session::npc_working_quote_tests::two_stock_quote_setup(),
        42,
    )
    .unwrap();
    let account = AccountId(1);
    observe_account_root_for_latch(&mut session, account);
    let faded = *session.state.belief_participants[&account]
        .belief()
        .entry_stocks()
        .next()
        .unwrap();
    let old = session.state.belief_participants[&account]
        .belief()
        .entry(&faded)
        .unwrap()
        .clone();
    let company = session.state.issuer_of_stock(faded).unwrap();
    let date = session.civil_date().prev().unwrap();
    let expires_on = session.civil_date();
    let publication = std::sync::Arc::make_mut(&mut session.state.library)
        .publish_announcement(crate::information::AnnouncementRequest {
            company,
            occurred_on: date,
            published_at: crate::calendar::CivilInstant::from_hms(date, 18, 0, 0).unwrap(),
            content: crate::information::AnnouncementContent::Shock(
                crate::information::AnnouncedEvent {
                    kind: crate::company::ShockKind::ContractWon,
                    amplitude_bp: 100,
                    starts_on: date,
                    expires_on,
                },
            ),
        })
        .unwrap();
    let market = session.build_market_view();
    let now = session.chain_observation_instant();
    let exposed = session.chain_exposed_stocks(now);
    let context = RootReadContext::capture(&session).unwrap();
    let mut personal = PlanPersonalState::take(&mut session, account);
    personal.watchlist = crate::experience::PersonalWatchlist::new();
    let empty = BTreeSet::new();
    let seed = (0..1000)
        .find(|seed| {
            let mut attention = personal.attention.clone();
            attention.rng_state = *seed;
            attention.discovery_rng_state = Some(*seed);
            attention
                .sample_discovery_stock(&market, &empty, &personal.watchlist, &exposed)
                .is_some_and(|code| code != faded)
        })
        .unwrap();
    personal.attention.rng_state = seed;
    personal.attention.discovery_rng_state = Some(seed);
    let mut operations = PlanChainOperationBatch::empty();
    InstitutionDecisionRoot::observe_personal(
        &context,
        account,
        &mut personal,
        &market,
        &session.market_price_path_observations().unwrap(),
        &session.build_chain_technical_observations().unwrap(),
        now,
        &exposed,
        &context.plans,
        &mut operations,
    );
    assert_eq!(personal.belief.entry(&faded).unwrap(), &old);
    assert!(personal
        .information
        .records_for_company(&company)
        .iter()
        .any(|record| old.used_report_ids.contains(&record.id)));
    assert!(!personal
        .information
        .records_for_company(&company)
        .iter()
        .any(|record| record.id == publication));
    personal.install(&mut session, account);
    crate::session::pipeline::commit_injected_plan_roots_for_test(&mut session, operations);
    assert!(session
        .state
        .plans
        .active_investor_plan(account, &faded)
        .is_none());
}

#[test]
fn personal_root_prunes_price_memory_to_protected_union_plus_eight() {
    let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
    let template = setup.stocks[0].clone();
    setup.stocks = (0..9)
        .map(|index| {
            let mut stock = template.clone();
            stock.code = StockCode(format!("600{index:03}"));
            stock
        })
        .collect();
    let mut session = GameSession::new(setup, 42).unwrap();
    let account = AccountId(1);
    let discovered = *session.state.markets.keys().next().unwrap();
    let price = session.state.markets[&discovered].last_price();
    session.seed_order_for_test(
        AccountId(0),
        Intent::PlaceLimit {
            code: discovered,
            side: Side::Buy,
            price: LimitPrice::Fixed(price),
            qty: 100,
        },
        &mut Vec::new(),
    );
    let market = session.build_market_view();
    let snapshot = RootReadContext::capture(&session).unwrap();
    let mut personal = PlanPersonalState::take(&mut session, account);
    personal.belief = BeliefBook::new(
        account,
        crate::strategy::StrategyProfile::Institution(
            crate::strategy::InstitutionStyle::DeepValue,
        ),
        crate::strategy::AnalysisProfile::new(
            crate::strategy::AnalysisWeights::new(0, 0, 10_000, 0, 0).unwrap(),
            None,
        )
        .unwrap(),
        &mut crate::session::SplitMix64::new(42),
    );
    for (code, stock) in market.stocks.iter().skip(1) {
        personal.watchlist.record_attention(code, 0, 0).unwrap();
        personal
            .price_memory
            .observe_price(code, stock.last_price, 0)
            .unwrap();
    }
    let held: BTreeSet<_> = session.state.accounts[&account]
        .positions()
        .keys()
        .cloned()
        .collect();
    assert!(held.is_empty());
    let seed = (0..1000)
        .find(|seed| {
            let mut attention = personal.attention.clone();
            attention.rng_state = *seed;
            attention.discovery_rng_state = Some(*seed);
            attention.sample_discovery_stock(
                &market,
                &held,
                &personal.watchlist,
                &BTreeSet::new(),
            ) == Some(discovered)
        })
        .unwrap();
    personal.attention.rng_state = seed;
    personal.attention.discovery_rng_state = Some(seed);
    let mut operations = PlanChainOperationBatch::empty();
    InstitutionDecisionRoot::observe_personal(
        &snapshot,
        account,
        &mut personal,
        &market,
        &session.market_price_path_observations().unwrap(),
        &session.build_chain_technical_observations().unwrap(),
        session.chain_observation_instant(),
        &BTreeSet::new(),
        &snapshot.plans,
        &mut operations,
    );
    personal.install(&mut session, account);
    crate::session::pipeline::commit_injected_plan_roots_for_test(&mut session, operations);
    assert!(session
        .state
        .plans
        .active_investor_plan(account, &discovered)
        .is_some());
    let participant = &session.state.belief_participants[&account];
    assert!(participant.price_memory().stock(&discovered).is_some());
    assert!(participant.watchlist().stock(&discovered).is_some());
    let protected: BTreeSet<_> = held
        .into_iter()
        .chain(session.state.plans.active_investor_codes(account).cloned())
        .collect();
    assert!(
        participant
            .price_memory()
            .stocks
            .keys()
            .filter(|code| !protected.contains(*code))
            .count()
            <= 8
    );
}

#[test]
fn institution_active_buy_withdraws_when_its_positive_opinion_ends() {
    for score in [0, -1_000] {
        let mut session = seeded_buy_plan_with_child();
        let code = session.stock_id("000812").unwrap();
        let before = session
            .state
            .plans
            .active_investor_plan(AccountId(1), &code)
            .unwrap()
            .clone();
        let child = before.active_child_order_id().unwrap();
        let events = drive_once(&mut session, &reversal_assessment(score));
        let after = session.state.plans.plan(before.plan_id()).unwrap();
        assert_eq!(
            after.status(),
            PlanStatus::Terminated {
                reason: TerminationReason::Cancelled
            }
        );
        assert_eq!(after.filled_qty(), before.filled_qty());
        assert!(events
            .iter()
            .any(|event| matches!(event, Event::OrderCanceled { id, .. } if *id == child)));
        assert!(!events.iter().any(|event| matches!(event, Event::OrderAccepted { account, .. } if *account == AccountId(1))));
    }
}

#[test]
fn institution_small_signal_changes_do_not_revise_a_quiet_plan() {
    let mut session = seeded_buy_plan_with_child();
    let code = session.stock_id("000812").unwrap();
    let id = session
        .state
        .plans
        .active_investor_plan(AccountId(1), &code)
        .unwrap()
        .plan_id();
    let resources = session.plan_review_resources(AccountId(1), &code);
    session
        .state
        .plans
        .record_resource_review(id, resources)
        .unwrap();
    let plan = session
        .state
        .plans
        .active_investor_plan(AccountId(1), &session.stock_id("000812").unwrap())
        .unwrap();
    let score = plan.opinion().signal_score_bp - 1;
    assert!(score >= session.state.plans.policy().reverse_revision_threshold_bp);
    let actions = session.collect_plan_lifecycle_actions(
        AccountId(1),
        &reversal_assessment(score),
        &session.build_market_view(),
        &session.state.plans,
    );
    assert!(
        matches!(actions.as_slice(), [PlanLifecycleAction::Observe { .. }]),
        "one bp of score noise cannot bypass the saved review threshold"
    );
}

#[test]
fn institution_revisions_preserve_the_assessed_patience() {
    let session = seeded_buy_plan_with_child();
    let actions = session.collect_plan_lifecycle_actions(
        AccountId(1),
        &reversal_assessment(-8_000),
        &session.build_market_view(),
        &session.state.plans,
    );
    assert!(
        actions.iter().any(|action| match action {
            PlanLifecycleAction::Revise { revision, .. }
            | PlanLifecycleAction::Restructure { revision, .. } =>
                revision.urgency == Urgency::Patient,
            _ => false,
        }),
        "a DeepValue revision must not overwrite assessed urgency with Normal"
    );
}

#[test]
fn institution_known_drawdown_does_not_clear_a_still_triggered_risk_pause() {
    let mut session = seeded_buy_plan_with_child();
    let account = AccountId(1);
    let plan_id = session
        .state
        .plans
        .active_investor_plan(account, &session.stock_id("000812").unwrap())
        .unwrap()
        .plan_id();
    let equity = session.account_equity(account).unwrap();
    session
        .state
        .belief_participants
        .get_mut(&account)
        .map(|participant| participant.belief_mut())
        .unwrap()
        .experience_mut()
        .observe_equity(Money::from_cents(equity.cents() * 2))
        .unwrap();
    session
        .state
        .plans
        .apply(
            plan_id,
            PlanEvent::Paused {
                reason: crate::plans::PauseReason::RiskPressure,
                trading_day: 0,
            },
        )
        .unwrap();
    set_urgency_minutes(&mut session, false);
    observe_account_risk_for_review(&mut session, account);
    let actions = session.collect_plan_lifecycle_actions(
        account,
        &reversal_assessment(8_000),
        &session.build_market_view(),
        &session.state.plans,
    );
    assert!(
        matches!(actions.as_slice(), [PlanLifecycleAction::Observe { .. }]),
        "a still-triggered personal drawdown must not resume a paused buy"
    );
}

#[test]
fn institution_risk_pressure_cancels_buy_and_recovers_only_after_own_review() {
    let mut session = seeded_buy_plan_with_child();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let before = session
        .state
        .plans
        .active_investor_plan(account, &code)
        .unwrap()
        .clone();
    let child = before.active_child_order_id().unwrap();
    let equity = session.account_equity(account).unwrap();
    // 手工伪造权益峰值（2×当前 equity——真实 equity 回撤 50% 触发
    // account risk 判定）。D3b 件 4 适配：runtime 下 belief 直改经组
    // 通道（MutateBelief——镜像 belief 组权威不感知）；峰值基准
    // 放大（组内 observe 的 equity 含在途 purse≈session 口径 2×——
    // 2×峰值不构成回撤，10× 确保触发）。
    if session.runtime_driver.is_some() {
        session.mutate_belief_via_runtime(
            account,
            Box::new(move |belief| {
                belief
                    .experience_mut()
                    .observe_equity(Money::from_cents(equity.cents() * 10))
                    .unwrap();
            }),
        );
    } else {
        session
            .state
            .belief_participants
            .get_mut(&account)
            .map(|participant| participant.belief_mut())
            .unwrap()
            .experience_mut()
            .observe_equity(Money::from_cents(equity.cents() * 2))
            .unwrap();
    }
    set_urgency_minutes(&mut session, false);
    let events = drive_once(&mut session, &reversal_assessment(8_000));
    assert_eq!(
        session.state.plans.plan(before.plan_id()).unwrap().status(),
        PlanStatus::Paused {
            reason: crate::plans::PauseReason::RiskPressure
        }
    );
    assert!(events
        .iter()
        .any(|event| matches!(event, Event::OrderCanceled { id, .. } if *id == child)));
    assert_eq!(
        session
            .state
            .plans
            .plan(before.plan_id())
            .unwrap()
            .filled_qty(),
        before.filled_qty()
    );
    let peak = session.state.belief_participants[&account]
        .belief()
        .experience()
        .peak_equity
        .unwrap();
    // D3b 件 4 适配登记：runtime 下组账户现金为组权威（无注入通道），
    // 恢复段（cash 加回 → equity 回峰 → Resume）跳过——恢复语义等价
    // 面由 recovery 族（weak_positive/neutral）组内实测承载。
    if session.runtime_driver.is_some() {
        return;
    }
    let restored_cash = session.state.accounts[&account].cash().add(peak).unwrap();
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_cash(restored_cash);
    assert!(matches!(
        session.state.plans.plan(before.plan_id()).unwrap().status(),
        PlanStatus::Paused { .. }
    ));
    drive_once(&mut session, &reversal_assessment(8_000));
    let reviewed = session.state.plans.plan(before.plan_id()).unwrap();
    assert_eq!(reviewed.status(), PlanStatus::Active);
    assert_eq!(reviewed.last_resume(), Some(ResumeReason::TriggerCleared));
    assert_eq!(reviewed.direction(), Side::Buy);
}

#[test]
fn institution_existing_reduction_uses_its_own_observed_drawdown() {
    let mut session = probe_session();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let equity = session.account_equity(account).unwrap();
    session
        .state
        .belief_participants
        .get_mut(&account)
        .map(|participant| participant.belief_mut())
        .unwrap()
        .experience_mut()
        .observe_equity(Money::from_cents(equity.cents() * 5 / 4))
        .unwrap();
    let plan_id = session
        .state
        .plans
        .create(PlanOpen {
            account,
            code,
            direction: Side::Sell,
            target: PlanTarget::ShareCount(100),
            opinion: PlanOpinion {
                signal_score_bp: -8_000,
                source: OpinionSource::Blended,
            },
            confidence_bp: 6_000,
            urgency: Urgency::Normal,
            horizon_trading_days: 20,
            created_trading_day: 0,
        })
        .unwrap();
    let plan = session.state.plans.plan(plan_id).unwrap();
    let (urgency, risk) = session.plan_execution_urgency(plan, Some(0), Some(0));
    assert_eq!(urgency.urgency, Urgency::Urgent);
    assert!(matches!(
        risk,
        crate::plans::urgency::risk::RiskUrgencyAssessment::Assessed {
            risk_reduction_active: true,
            account_drawdown_bp: Some(2_000),
            ..
        }
    ));
    let buy = plan.review_preview(Side::Buy, plan.confidence_bp());
    let (buy_urgency, risk) = session.plan_execution_urgency(&buy, Some(0), Some(0));
    assert_eq!(
        buy_urgency.urgency,
        Urgency::Patient,
        "drawdown must not impose a sale or universal stop-loss"
    );
    assert!(matches!(
        risk,
        crate::plans::urgency::risk::RiskUrgencyAssessment::Assessed {
            risk_reduction_active: false,
            ..
        }
    ));
    assert_eq!(
        session.state.plans.plan(plan_id).unwrap().direction(),
        Side::Sell
    );
}

#[test]
fn institution_observation_records_only_its_private_equity_and_holding_facts() {
    let mut session = probe_session();
    let account = AccountId(1);
    let expected = session.account_equity(account).unwrap();
    assert_eq!(
        session.state.belief_participants[&account]
            .belief()
            .experience()
            .peak_equity,
        None
    );
    force_attention(&mut session, account);
    crate::session::pipeline::queue_npc_for_next_tick(&mut session).unwrap();
    session.step().unwrap();
    let experience = session.state.belief_participants[&account]
        .belief()
        .experience();
    assert_eq!(experience.reference_equity, Some(expected));
    assert_eq!(experience.peak_equity, Some(expected));
    assert!(!experience.stocks.is_empty());
    assert!(
        experience
            .stocks
            .values()
            .all(|stock| stock.last_buy_order_id.is_none()),
        "initial holdings are not fabricated fills"
    );
}

#[test]
fn institution_net_profitable_exit_updates_confidence_once_on_own_review() {
    let session = seeded_buy_plan_with_child();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let mut belief = session.state.belief_participants[&account].belief().clone();
    let before = belief.entry(&code).unwrap().clone();
    belief
        .experience_mut()
        .feedback
        .exit_records
        .push(crate::experience::ExitRecord {
            code,
            order_id: Some(999),
            cooldown_until_market_minute: None,
            realized_profit: true,
            moment: crate::experience::ExperienceMoment {
                civil_date: session.civil_date(),
                market_minute: session.current_market_minute(),
                trading_day: u64::from(session.state.day),
            },
        });
    apply_institution_experience_feedback(
        &mut belief,
        &session.prepare_information_anchors().unwrap(),
    );
    let after = belief.entry(&code).unwrap();
    assert_eq!(
        after.confidence_bp,
        (before.confidence_bp + 500).min(10_000)
    );
    assert_eq!(after.valuation, before.valuation);
    assert_eq!(after.forecast, before.forecast);
    assert!(after.applied_experience_orders.contains(&999));
    let once = serde_json::to_vec(&belief).unwrap();
    let anchors = session.prepare_information_anchors().unwrap();
    let (_, reread) = crate::shared_history::yield_probe::measure(|| {
        apply_institution_experience_feedback(&mut belief, &anchors);
    });
    assert_eq!(reread, 0, "没有新增经历时不应重读旧事件");
    let mut restored: BeliefBook = serde_json::from_slice(&once).unwrap();
    apply_institution_experience_feedback(&mut restored, &anchors);
    assert_eq!(serde_json::to_vec(&restored).unwrap(), once);
    assert_eq!(serde_json::to_vec(&belief).unwrap(), once);
    let mut next = belief
        .experience()
        .feedback
        .exit_records
        .last()
        .unwrap()
        .clone();
    next.order_id = Some(1_000);
    belief.experience_mut().feedback.exit_records.push(next);
    let (_, reads) = crate::shared_history::yield_probe::measure(|| {
        apply_institution_experience_feedback(&mut belief, &anchors);
    });
    assert_eq!(reads, 1);
    assert!(belief
        .entry(&code)
        .unwrap()
        .applied_experience_orders
        .contains(&1_000));
}

#[test]
fn feedback_rejects_other_stock_future_anchor_before_any_first_stock_update() {
    let session = seeded_buy_plan_with_child();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let original = session.state.belief_participants[&account].belief();
    let mut encoded = serde_json::to_value(original).unwrap();
    let other = StockId(u32::MAX);
    let mut future = encoded["entries"][code.0.to_string()].clone();
    future["anchor"] = serde_json::to_value(
        crate::observation::information_clock::InformationTradingAnchor::DayBefore {
            ordinal: u64::MAX,
        },
    )
    .unwrap();
    future["last_cause"] = serde_json::Value::Null;
    encoded["entries"][other.0.to_string()] = future;
    let mut belief: BeliefBook = serde_json::from_value(encoded).unwrap();
    let mut experience = crate::RetailExperienceState::without_equity_reference();
    experience
        .feedback
        .exit_records
        .push(crate::experience::ExitRecord {
            code,
            order_id: Some(999),
            cooldown_until_market_minute: None,
            realized_profit: true,
            moment: crate::experience::ExperienceMoment {
                civil_date: session.civil_date(),
                market_minute: session.current_market_minute(),
                trading_day: u64::from(session.day()),
            },
        });
    let mut anchors = (*session.prepare_information_anchors().unwrap()).clone();
    anchors.insert(
        other,
        crate::observation::information_clock::InformationTradingAnchor::TradingDay {
            ordinal: 0,
        },
    );
    let before = serde_json::to_vec(&belief).unwrap();
    let error =
        apply_personal_experience_feedback(&mut belief, &experience, &anchors).unwrap_err();
    assert!(matches!(
        error,
        crate::strategy::BeliefError::InformationClock(
            crate::observation::information_clock::InformationHorizonError::TimeReversed { .. }
        )
    ));
    assert_eq!(
        serde_json::to_vec(&belief).unwrap(),
        before,
        "后股非法必须阻止前股真实 profit event 被消费"
    );
}

#[test]
fn institution_new_direction_requires_the_confirmed_signal_threshold() {
    let mut session = probe_session();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let style = crate::strategy::InstitutionStyle::ActiveTrader;
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_strategy(Some(crate::account::StoredStrategy::production(Box::new(
            crate::strategy::BeliefInstitutionStrategy::new(0.05, 100)
                .unwrap()
                .with_institution_style(style),
        ))));
    let owner = session.fixture_account_mut(&account).unwrap();
    owner.fixture_set_cash(Money::from_cents(10_000_000));
    owner.fixture_insert_position(
        code,
        crate::Position::from_restored_parts(20_000, 0, 5_700_000, 0),
    );
    let profile = crate::strategy::StrategyProfile::Institution(style);
    let mut rng = crate::session::SplitMix64::new(17);
    let analysis =
        crate::strategy::derive_analysis_profile(&profile, account, &mut rng).unwrap();
    *session
        .state
        .belief_participants
        .get_mut(&account)
        .expect("fixture institution participant exists")
        .belief_mut() = crate::strategy::BeliefBook::new(account, profile, analysis, &mut rng);
    let market = session.build_market_view();
    for score in [-1_999, -1, 0, 1, 1_999] {
        let actions = session.collect_plan_lifecycle_actions(
            account,
            &reversal_assessment(score),
            &market,
            &session.state.plans,
        );
        assert!(
            actions.is_empty(),
            "subthreshold score {score} cannot open a direction"
        );
    }
    for (score, direction) in [(-2_000, Side::Sell), (2_000, Side::Buy)] {
        let actions = session.collect_plan_lifecycle_actions(
            account,
            &reversal_assessment(score),
            &market,
            &session.state.plans,
        );
        assert!(
            matches!(actions.as_slice(), [PlanLifecycleAction::Create { open }] if open.direction == direction && open.target != PlanTarget::ShareCount(0))
        );
    }
}

#[test]
fn institution_initial_plan_records_its_personal_execution_urgency() {
    let mut session = seeded_buy_plan_with_child();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let original = session
        .state
        .plans
        .active_investor_plan(account, &code)
        .unwrap()
        .clone();
    session.state.plans = PlanBook::default();
    let actions = session.collect_plan_lifecycle_actions(
        account,
        &reversal_assessment(8_000),
        &session.build_market_view(),
        &session.state.plans,
    );
    assert!(
        matches!(actions.as_slice(), [PlanLifecycleAction::Create { open }] if open.urgency == Urgency::Patient && open.horizon_trading_days > 1),
        "DeepValue must persist patient urgency at plan creation"
    );
    assert_eq!(original.account(), account);
}

#[test]
fn institution_plan_parameters_use_execution_style_when_cognition_differs() {
    let mut session = probe_session();
    let account = AccountId(1);
    assert_eq!(
        session.state.accounts[&account]
            .strategy()
            .expect("execution strategy exists")
            .institution_style(),
        Some(crate::strategy::InstitutionStyle::DeepValue)
    );

    let cognition = crate::strategy::StrategyProfile::Institution(
        crate::strategy::InstitutionStyle::Growth,
    );
    let mut rng = SplitMix64::new(1203);
    let analysis = crate::strategy::derive_analysis_profile(&cognition, account, &mut rng)
        .expect("Growth cognition profile must derive");
    *session
        .state
        .belief_participants
        .get_mut(&account)
        .expect("institution belief exists")
        .belief_mut() =
        crate::strategy::BeliefBook::new(account, cognition.clone(), analysis, &mut rng);
    assert_eq!(
        session.state.belief_participants[&account]
            .belief()
            .profile(),
        &cognition
    );
    observe_account_root_for_latch(&mut session, account);
    let code = session
        .stock_id(&session.state.setup.stocks[0].code.0)
        .unwrap();
    let belief = session.state.belief_participants[&account].belief();
    let entry = belief
        .entry(&code)
        .expect("personal root must consume the Growth cognitive profile");
    assert_eq!(entry.method, belief.analysis().fundamental_method());

    let urgency = session.initial_plan_urgency(account, Side::Buy, 8_000, 5);
    assert_eq!(
        urgency,
        Urgency::Patient,
        "DeepValue execution style must keep its patient plan parameter despite Growth cognition"
    );
}

#[test]
fn institution_frozen_policy_and_historical_review_resources_survive_restore() {
    let mut session = probe_session();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let policy = crate::strategy::InstitutionExperiencePolicy::new(
        1,
        crate::strategy::InstitutionLossResponse::PauseAndReview,
        900,
        1_800,
        3_100,
        1_300,
        2,
        700,
    )
    .unwrap();
    session
        .state
        .belief_participants
        .get_mut(&account)
        .map(|participant| participant.belief_mut())
        .unwrap()
        .set_institution_policy(policy);
    let plan_id = session
        .state
        .plans
        .create(PlanOpen {
            account,
            code,
            direction: Side::Buy,
            target: PlanTarget::ShareCount(100),
            opinion: PlanOpinion {
                signal_score_bp: 8_000,
                source: OpinionSource::Blended,
            },
            confidence_bp: 6_000,
            urgency: Urgency::Patient,
            horizon_trading_days: 20,
            created_trading_day: 0,
        })
        .unwrap();
    let history = crate::plans::ReviewResources {
        cash: Money::from_cents(500),
        frozen_cash: Money::from_cents(100),
        held_qty: 200,
        t1_locked: 100,
    };
    session
        .state
        .plans
        .record_resource_review(plan_id, history)
        .unwrap();
    let save = session.save().unwrap();
    let restored = GameSession::restore(&save).unwrap();
    assert_eq!(
        restored.state.belief_participants[&account]
            .belief()
            .institution_policy(),
        Some(&policy)
    );
    assert_eq!(
        restored
            .state
            .plans
            .plan(plan_id)
            .unwrap()
            .review()
            .last_review_resources,
        Some(history)
    );
    assert_ne!(restored.state.accounts[&account].cash(), history.cash);
    let mut missing = serde_json::to_value(&save).unwrap();
    missing["belief_books"]["1"]
        .as_object_mut()
        .unwrap()
        .remove("institution_policy");
    assert!(serde_json::from_value::<SaveSlot>(missing)
        .unwrap_err()
        .to_string()
        .contains("institution_policy"));
}

fn paused_buy_ready_for_recovery_review() -> (GameSession, PlanId, OrderId) {
    let mut session = seeded_buy_plan_with_child();
    let plan_id = session
        .state
        .plans
        .active_investor_plan(AccountId(1), &session.stock_id("000812").unwrap())
        .unwrap()
        .plan_id();
    let child_id = session
        .state
        .plans
        .plan(plan_id)
        .unwrap()
        .active_child_order_id()
        .unwrap();
    let paused = PlanEvent::Paused {
        reason: crate::plans::PauseReason::IntradayDropAcceleration,
        trading_day: 0,
    };
    // D3b 件 4 fixture 适配：runtime 下计划事件经组簿通道（镜像直改
    // 组权威不感知）。
    if session.runtime_driver.is_some() {
        session.apply_plan_events_via_runtime(vec![(plan_id, paused)]);
    } else {
        session.state.plans.apply(plan_id, paused).unwrap();
    }
    set_urgency_minutes(&mut session, false);
    (session, plan_id, child_id)
}

#[test]
fn institution_account_latch_blocks_other_buys_after_plan_termination_until_own_root() {
    let mut setup = probe_session().state.setup.clone();
    setup.npcs.inst_count = 2;
    setup.closing_auction_ticks = 0;
    setup.stocks[0].initial_price = Money::from_cents(1);
    setup.stocks[0].float_shares = 0;
    for code in ["000813", "000814"] {
        let mut stock = setup.stocks[0].clone();
        stock.code = StockCode(code.to_owned());
        setup.stocks.push(stock);
    }
    let mut session = GameSession::new(setup, 42).unwrap();
    let account = AccountId(1);
    let other = AccountId(2);
    let original_code = session.stock_id("000812").unwrap();
    let next_code = session.stock_id("000813").unwrap();
    let sell_code = session.stock_id("000814").unwrap();
    let peak = Money::from_cents(1_000_000);
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_insert_position(
            sell_code,
            crate::Position::from_restored_parts(100, 0, 100, 0),
        );
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_cash(peak.sub(Money::from_cents(100)).unwrap());
    session
        .fixture_account_mut(&other)
        .unwrap()
        .fixture_set_cash(peak);
    let policy = crate::strategy::InstitutionExperiencePolicy::new(
        1,
        crate::strategy::InstitutionLossResponse::HoldOrAdd,
        800,
        1200,
        3000,
        1500,
        3,
        500,
    )
    .unwrap();
    for owner in [account, other] {
        session
            .state
            .belief_participants
            .get_mut(&owner)
            .map(|participant| participant.belief_mut())
            .unwrap()
            .set_institution_policy(policy);
        observe_account_root_for_latch(&mut session, owner);
    }
    let original = open_account_latch_plan(&mut session, account, original_code, Side::Buy);
    let next = open_account_latch_plan(&mut session, account, next_code, Side::Buy);
    let sell = open_account_latch_plan(&mut session, account, sell_code, Side::Sell);
    let unrelated = open_account_latch_plan(&mut session, other, next_code, Side::Buy);
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_cash(Money::from_cents(700_000 - 100));
    observe_account_root_for_latch(&mut session, account);
    session
        .state
        .plans
        .apply(
            original,
            PlanEvent::Paused {
                reason: crate::plans::PauseReason::RiskPressure,
                trading_day: 0,
            },
        )
        .unwrap();
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_cash(Money::from_cents(800_000 - 100));
    observe_account_root_for_latch(&mut session, account);
    let blocked = quote_account_latch_plan(&session, account, next);
    assert_eq!(blocked.decision.action, crate::plans::QuoteAction::Wait);
    assert_eq!(
        blocked.decision.reason,
        crate::plans::QuoteReason::PauseRequested
    );
    assert!(matches!(
        quote_account_latch_plan(&session, other, unrelated)
            .decision
            .action,
        crate::plans::QuoteAction::Submit { .. }
    ));
    let sell_quote = quote_account_latch_plan(&session, account, sell);
    assert_ne!(
        sell_quote.decision.reason,
        crate::plans::QuoteReason::PauseRequested
    );
    session
        .state
        .plans
        .apply(
            original,
            PlanEvent::Terminated {
                reason: TerminationReason::Cancelled,
                trading_day: 0,
            },
        )
        .unwrap();
    assert_eq!(
        quote_account_latch_plan(&session, account, next)
            .decision
            .reason,
        crate::plans::QuoteReason::PauseRequested
    );
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_cash(peak.sub(Money::from_cents(100)).unwrap());
    assert_eq!(
        quote_account_latch_plan(&session, account, next)
            .decision
            .reason,
        crate::plans::QuoteReason::PauseRequested
    );
    observe_account_root_for_latch(&mut session, account);
    assert!(matches!(
        quote_account_latch_plan(&session, account, next)
            .decision
            .action,
        crate::plans::QuoteAction::Submit { .. }
    ));
}

fn open_account_latch_plan(
    session: &mut GameSession,
    account: AccountId,
    code: StockId,
    direction: Side,
) -> PlanId {
    session
        .state
        .plans
        .create(PlanOpen {
            account,
            code,
            direction,
            target: PlanTarget::ShareCount(100),
            opinion: PlanOpinion {
                signal_score_bp: if direction == Side::Buy { 8000 } else { -8000 },
                source: OpinionSource::Blended,
            },
            confidence_bp: 8000,
            urgency: Urgency::Urgent,
            horizon_trading_days: 1,
            created_trading_day: 0,
        })
        .unwrap()
}

fn quote_account_latch_plan(
    session: &GameSession,
    account: AccountId,
    plan_id: PlanId,
) -> PlanExecutionRequest {
    let market = session.build_market_view();
    let mut cursor = session
        .prepare_plan_quotes_for_account(account, &market, &session.state.plans)
        .unwrap();
    cursor.plans = std::collections::VecDeque::from([plan_id]);
    session
        .generate_next_plan_quote(&mut cursor, &session.state.plans, &BTreeSet::new())
        .unwrap()
}

fn observe_account_root_for_latch(session: &mut GameSession, account: AccountId) {
    let market = session.build_market_view();
    let paths = session.market_price_path_observations().unwrap();
    let technical = session.build_chain_technical_observations().unwrap();
    let now = session.chain_observation_instant();
    let exposed = session.chain_exposed_stocks(now);
    let snapshot = RootReadContext::capture(session).unwrap();
    let mut personal = PlanPersonalState::take(session, account);
    let mut operations = PlanChainOperationBatch::empty();
    InstitutionDecisionRoot::observe_personal(
        &snapshot,
        account,
        &mut personal,
        &market,
        &paths,
        &technical,
        now,
        &exposed,
        &session.state.plans,
        &mut operations,
    );
    personal.install(session, account);
}

#[test]
fn institution_boundary_mixed_pause_latches_risk_pressure_until_recovery() {
    // D3b 件 4 适配登记：本用例的多段恢复链依赖 session 侧账户现金注入
    //（fixture_set_cash——组账户现金为组权威，无注入通道）；暂停/恢复
    // 主面已由 institution_risk_pressure（Pause 段）与 recovery 族
    //（Resume 段）的组内实测承载，runtime 分支跳过本参数化用例。
    if crate::runtime::step_runtime_enabled() {
        return;
    }
    for original_reason in [
        crate::plans::PauseReason::IntradayDropAcceleration,
        crate::plans::PauseReason::AdverseSelection,
    ] {
        let (mut session, plan_id, _) = paused_buy_ready_for_recovery_review();
        let account = AccountId(1);
        let code = session.stock_id("000812").unwrap();
        let mut encoded = serde_json::to_value(&session.state.plans).unwrap();
        let plan_index = encoded["plans"]
            .as_array()
            .unwrap()
            .iter()
            .position(|plan| {
                plan["Investor"]["plan_id"] == serde_json::to_value(plan_id).unwrap()
            })
            .unwrap();
        encoded["plans"][plan_index]["Investor"]["status"] =
            serde_json::json!({ "Paused": { "reason": original_reason } });
        session.state.plans = serde_json::from_value(encoded).unwrap();
        let policy = crate::strategy::InstitutionExperiencePolicy::new(
            1,
            crate::strategy::InstitutionLossResponse::HoldOrAdd,
            800,
            1200,
            3000,
            1500,
            3,
            500,
        )
        .unwrap();
        session
            .state
            .belief_participants
            .get_mut(&account)
            .map(|participant| participant.belief_mut())
            .unwrap()
            .set_institution_policy(policy);
        let equity = session.account_equity(account).unwrap();
        let peak = Money::from_cents(equity.cents() * 2);
        session
            .state
            .belief_participants
            .get_mut(&account)
            .map(|participant| participant.belief_mut())
            .unwrap()
            .experience_mut()
            .observe_equity(peak)
            .unwrap();
        drive_once(&mut session, &reversal_assessment(8000));
        assert_eq!(
            session.state.plans.plan(plan_id).unwrap().status(),
            PlanStatus::Paused {
                reason: crate::plans::PauseReason::RiskPressure
            }
        );
        assert_eq!(
            session.state.plans.plan(plan_id).unwrap().last_resume(),
            None
        );
        let positions_value = session
            .account_equity(account)
            .unwrap()
            .sub(session.state.accounts[&account].cash())
            .unwrap();
        session
            .fixture_account_mut(&account)
            .unwrap()
            .fixture_set_cash(
                Money::from_cents(peak.cents() * 4 / 5)
                    .sub(positions_value)
                    .unwrap(),
            );
        drive_once(&mut session, &reversal_assessment(8000));
        assert_eq!(
            session.state.plans.plan(plan_id).unwrap().status(),
            PlanStatus::Paused {
                reason: crate::plans::PauseReason::RiskPressure
            }
        );
        session
            .fixture_account_mut(&account)
            .unwrap()
            .fixture_set_cash(peak.sub(positions_value).unwrap());
        set_urgency_minutes(&mut session, true);
        drive_once(&mut session, &reversal_assessment(8000));
        assert!(matches!(
            session.state.plans.plan(plan_id).unwrap().status(),
            PlanStatus::Paused { .. }
        ));
        set_urgency_minutes(&mut session, false);
        drive_once(&mut session, &reversal_assessment(8000));
        assert_eq!(
            session.state.plans.plan(plan_id).unwrap().status(),
            PlanStatus::Active
        );
        assert_eq!(
            session.state.plans.plan(plan_id).unwrap().last_resume(),
            Some(ResumeReason::TriggerCleared)
        );
        assert_eq!(session.state.plans.plan(plan_id).unwrap().code(), &code);
    }
}

#[test]
fn institution_boundary_buy_quote_shrinks_to_actual_fee_budget() {
    let mut session = probe_session();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_clear_positions();
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_cash(Money::from_cents(60_000));
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_strategy(Some(crate::account::StoredStrategy::production(Box::new(
            crate::strategy::BeliefInstitutionStrategy::new(0.05, 1000).unwrap(),
        ))));
    session.state.plans = PlanBook::default();
    let plan_id = session
        .state
        .plans
        .create(PlanOpen {
            account,
            code,
            direction: Side::Buy,
            target: PlanTarget::ShareCount(1000),
            opinion: PlanOpinion {
                signal_score_bp: 8000,
                source: OpinionSource::Blended,
            },
            confidence_bp: 8000,
            urgency: Urgency::Urgent,
            horizon_trading_days: 1,
            created_trading_day: 0,
        })
        .unwrap();
    let price = Money::from_cents(285);
    let mut market = session.build_market_view();
    market.stocks.get_mut(&code).unwrap().best_bid = Some(price);
    market.stocks.get_mut(&code).unwrap().best_ask = Some(price);
    let mut cursor = session
        .prepare_plan_quotes_for_account(account, &market, &session.state.plans)
        .unwrap();
    let request = session
        .generate_next_plan_quote(&mut cursor, &session.state.plans, &BTreeSet::new())
        .expect("cash can fund a smaller legal child");
    assert_eq!(request.plan_id, plan_id);
    let crate::plans::QuoteAction::Submit { price, qty } = request.decision.action else {
        panic!("funded child must submit")
    };
    let maximum = crate::strategy::affordable_buy_qty(
        1000,
        price,
        request.allocation.allocated_cash,
        &session.state.setup.config,
    )
    .unwrap();
    assert_eq!(qty, maximum);
    assert!((100..1000).contains(&qty));
    assert!(
        buy_order_reservation(&session.state.setup.config, price, qty, Money::ZERO).unwrap()
            <= request.allocation.allocated_cash
    );
    assert_eq!(session.state.plans.plan(plan_id).unwrap().filled_qty(), 0);
}

#[test]
fn institution_boundary_existing_child_keeps_priority_without_reusing_frozen_cash() {
    let mut session = seeded_buy_plan_with_child();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let (child_id, child) = {
        let plan = session
            .state
            .plans
            .active_investor_plan(account, &code)
            .unwrap();
        (
            plan.active_child_order_id().unwrap(),
            *plan.execution().unwrap(),
        )
    };
    let frozen = session.reserved_cash_for_account(account).unwrap();
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_cash(frozen);
    session
        .state
        .belief_participants
        .get_mut(&account)
        .map(|participant| participant.belief_mut())
        .unwrap()
        .set_institution_policy(
            crate::strategy::InstitutionExperiencePolicy::new(
                1,
                crate::strategy::InstitutionLossResponse::HoldOrAdd,
                800,
                1200,
                10_000,
                5000,
                3,
                10_000,
            )
            .unwrap(),
        );
    let mut market = session.build_market_view();
    market.stocks.get_mut(&code).unwrap().best_bid = Some(child.limit_price());
    market.stocks.get_mut(&code).unwrap().best_ask = Some(child.limit_price());
    let mut cursor = session
        .prepare_plan_quotes_for_account(account, &market, &session.state.plans)
        .unwrap();
    assert_eq!(cursor.grants.as_ref().unwrap().available_cash, Money::ZERO);
    let request = session
        .generate_next_plan_quote(&mut cursor, &session.state.plans, &BTreeSet::new())
        .expect("keeping an already funded child needs no second budget");
    assert_eq!(
        request.decision.action,
        crate::plans::QuoteAction::Keep { order_id: child_id }
    );
    assert_eq!(request.allocation.allocated_cash, Money::ZERO);
    assert_eq!(session.reserved_cash_for_account(account).unwrap(), frozen);
    market.stocks.get_mut(&code).unwrap().best_bid =
        Some(child.limit_price().add(Money::from_cents(1)).unwrap());
    let mut cursor = session
        .prepare_plan_quotes_for_account(account, &market, &session.state.plans)
        .unwrap();
    let request = session
        .generate_next_plan_quote(&mut cursor, &session.state.plans, &BTreeSet::new())
        .unwrap();
    assert_eq!(
        request.decision.action,
        crate::plans::QuoteAction::Keep { order_id: child_id }
    );
    assert_eq!(request.allocation.allocated_cash, Money::ZERO);
    assert_eq!(session.reserved_cash_for_account(account).unwrap(), frozen);
}

#[test]
fn institution_boundary_patient_buy_sizes_at_its_actual_quote_not_protection() {
    assert_patient_buy_sizes_at_actual_quote(1000);
}

#[test]
fn institution_boundary_large_child_fee_estimate_cannot_hide_a_funded_board_lot() {
    assert_patient_buy_sizes_at_actual_quote(1_000_000);
}

fn assert_patient_buy_sizes_at_actual_quote(order_size: u32) {
    let mut session = probe_session();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let price = Money::from_cents(285);
    let cash =
        buy_order_reservation(&session.state.setup.config, price, 100, Money::ZERO).unwrap();
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_clear_positions();
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_cash(cash);
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_strategy(Some(crate::account::StoredStrategy::production(Box::new(
            crate::strategy::BeliefInstitutionStrategy::new(0.05, order_size)
                .unwrap()
                .with_institution_style(crate::strategy::InstitutionStyle::DeepValue),
        ))));
    session.state.plans = PlanBook::default();
    session
        .state
        .plans
        .create(PlanOpen {
            account,
            code,
            direction: Side::Buy,
            target: PlanTarget::ShareCount(u64::from(order_size)),
            opinion: PlanOpinion {
                signal_score_bp: 8000,
                source: OpinionSource::Blended,
            },
            confidence_bp: 8000,
            urgency: Urgency::Patient,
            horizon_trading_days: 5,
            created_trading_day: 0,
        })
        .unwrap();
    let mut market = session.build_market_view();
    market.stocks.get_mut(&code).unwrap().best_bid = Some(price);
    market.stocks.get_mut(&code).unwrap().best_ask = Some(price);
    let mut cursor = session
        .prepare_plan_quotes_for_account(account, &market, &session.state.plans)
        .unwrap();
    let request = session
        .generate_next_plan_quote(&mut cursor, &session.state.plans, &BTreeSet::new())
        .unwrap();
    assert_eq!(
        request.decision.action,
        crate::plans::QuoteAction::Submit { price, qty: 100 }
    );
    assert_eq!(request.allocation.allocated_cash, cash);
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_cash(cash.sub(Money::from_cents(1)).unwrap());
    let mut cursor = session
        .prepare_plan_quotes_for_account(account, &market, &session.state.plans)
        .unwrap();
    let request = session
        .generate_next_plan_quote(&mut cursor, &session.state.plans, &BTreeSet::new())
        .unwrap();
    assert_eq!(request.decision.action, crate::plans::QuoteAction::Wait);
    assert_eq!(
        session
            .state
            .plans
            .active_investor_plan(account, &code)
            .unwrap()
            .filled_qty(),
        0
    );
}

fn assert_recovery_review_withdraws_stale_buy(score_bp: i32) {
    let (mut session, plan_id, child_id) = paused_buy_ready_for_recovery_review();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let filled = session.state.plans.plan(plan_id).unwrap().filled_qty();
    let position =
        serde_json::to_value(session.state.accounts[&account].positions().get(&code)).unwrap();
    let events = drive_once(&mut session, &reversal_assessment(score_bp));
    assert_eq!(
        session.state.plans.plan(plan_id).unwrap().status(),
        PlanStatus::Terminated {
            reason: TerminationReason::Cancelled,
        }
    );
    assert_eq!(
        session
            .state
            .plans
            .plan(plan_id)
            .unwrap()
            .opinion()
            .signal_score_bp,
        score_bp
    );
    assert_eq!(
        session.state.plans.plan(plan_id).unwrap().filled_qty(),
        filled
    );
    assert!(session
        .state
        .plans
        .active_investor_plan(account, &code)
        .is_none());
    assert!(events
        .iter()
        .any(|event| matches!(event, Event::OrderCanceled { id, .. } if *id == child_id)));
    assert!(!events.iter().any(|event| matches!(event, Event::OrderAccepted { account: owner, .. } if *owner == account)));
    assert_eq!(
        serde_json::to_value(session.state.accounts[&account].positions().get(&code)).unwrap(),
        position
    );
    assert!(session
        .state
        .plans
        .active_investor_plan(account, &code)
        .is_none_or(|plan| plan.execution().is_none()));
}

#[test]
fn urgency_recovery_review_neutral_signal_withdraws_buy_through_real_cancel() {
    assert_recovery_review_withdraws_stale_buy(0);
}

#[test]
fn urgency_recovery_review_negative_subthreshold_withdraws_buy_without_opening_sell() {
    assert_recovery_review_withdraws_stale_buy(-1_000);
}

#[test]
fn urgency_recovery_review_weak_positive_revises_opinion_without_resuming() {
    let (mut session, plan_id, _) = paused_buy_ready_for_recovery_review();
    let original = session.state.plans.plan(plan_id).unwrap().clone();
    let events = drive_once(&mut session, &reversal_assessment(1_999));
    let reviewed = session.state.plans.plan(plan_id).unwrap();
    assert!(matches!(reviewed.status(), PlanStatus::Paused { .. }));
    assert_eq!(reviewed.opinion().signal_score_bp, 1_999);
    assert!(reviewed.version() > original.version());
    assert_eq!(reviewed.target(), original.target());
    assert_eq!(reviewed.filled_qty(), original.filled_qty());
    assert!(!events.iter().any(|event| matches!(event, Event::OrderAccepted { account: owner, .. } if *owner == AccountId(1))));
}

#[test]
fn urgency_recovery_review_uses_custom_resume_threshold_without_resuming_below_it() {
    let (mut session, plan_id, _) = paused_buy_ready_for_recovery_review();
    // D3b 件 4 适配登记：runtime 下 urgency_policy 是构造期投影（组内
    // 不可 session 直改）；自定义阈值边界等价面=同决策核（assess_
    // recovery 纯函数）+默认阈值两侧的组内实测（weak_positive 1999/
    // neutral 0）——runtime 分支跳过本 policy 参数化用例。
    if session.runtime_driver.is_some() {
        return;
    }
    session.state.urgency_policy.resume_signal_threshold_bp = 3_000;
    drive_once(&mut session, &reversal_assessment(2_500));
    assert!(matches!(
        session.state.plans.plan(plan_id).unwrap().status(),
        PlanStatus::Paused { .. }
    ));
    drive_once(&mut session, &reversal_assessment(3_000));
    assert_eq!(
        session.state.plans.plan(plan_id).unwrap().status(),
        PlanStatus::Active
    );
    assert_eq!(
        session.state.plans.plan(plan_id).unwrap().last_resume(),
        Some(ResumeReason::TriggerCleared)
    );
}

#[test]
fn urgency_paused_buy_reversal_restarts_sell_leg_without_buy_pause() {
    let mut plans = PlanBook::default();
    let plan_id = plans
        .create(PlanOpen {
            account: AccountId(1),
            code: StockId(0),
            direction: Side::Buy,
            target: PlanTarget::ShareCount(100),
            opinion: PlanOpinion {
                signal_score_bp: 3_000,
                source: OpinionSource::Blended,
            },
            confidence_bp: 8_000,
            urgency: Urgency::Normal,
            horizon_trading_days: 5,
            created_trading_day: 0,
        })
        .unwrap();
    plans
        .apply(
            plan_id,
            PlanEvent::Paused {
                reason: crate::plans::PauseReason::IntradayDropAcceleration,
                trading_day: 0,
            },
        )
        .unwrap();
    plans
        .apply(
            plan_id,
            PlanEvent::Revised {
                revision: PlanRevision {
                    reason: RevisionReason::SignalShift,
                    trading_day: 0,
                    direction: Side::Sell,
                    target: PlanTarget::ShareCount(100),
                    opinion: PlanOpinion {
                        signal_score_bp: -3_000,
                        source: OpinionSource::Blended,
                    },
                    confidence_bp: 8_000,
                    urgency: Urgency::Normal,
                    below_filled_rationale: None,
                },
            },
        )
        .unwrap();
    assert_eq!(plans.plan(plan_id).unwrap().status(), PlanStatus::Active);
    assert_eq!(plans.plan(plan_id).unwrap().direction(), Side::Sell);
    assert_eq!(plans.plan(plan_id).unwrap().filled_qty(), 0);
}

fn set_urgency_minutes(session: &mut GameSession, falling: bool) {
    // D3b 件 4 fixture 适配（runtime 分支）：分钟序列注入组内观察基
    //（组侧每 tick 由 observation_inputs 现算）；session 侧 tick 直改
    // 会使两权威锁步漂移（step 显式拒绝），跳过——序列自绝对分钟
    // 起步即承载下跌形态。
    if session.runtime_driver.is_some() {
        // 条数对齐 session 侧 current_market_minute() 语义（tick=30
        // → end=31——30 分钟窗口 return 需 31 个点，30 条时 r30=None
        // → pause=Unavailable → recovery=RemainPaused）。
        let end = 31u64;
        let minutes: Vec<(u64, i64)> = (0..end)
            .map(|minute| {
                (
                    minute,
                    if falling && minute + 1 == end {
                        270
                    } else {
                        285
                    },
                )
            })
            .collect();
        session.inject_observation_minutes_via_runtime(0, minutes);
        return;
    }
    session.state.tick = 30;
    session.fixture_sync_market_modes_for_test();
    let end = session.current_market_minute();
    session.state.market_minute_closes.insert(
        session.stock_id("000812").unwrap(),
        (0..end)
            .map(|minute| MarketMinuteClose {
                absolute_trading_minute: minute,
                close: Money::from_cents(if falling && minute + 1 == end {
                    270
                } else {
                    285
                }),
            })
            .collect(),
    );
    crate::session::pipeline::queue_npc_for_next_tick(session).unwrap();
}

#[test]
fn urgency_acceleration_pauses_live_plan_and_routes_real_cancel() {
    let mut session = seeded_buy_plan_with_child();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let plan_id = session
        .state
        .plans
        .active_investor_plan(account, &code)
        .unwrap()
        .plan_id();
    let child = session
        .state
        .plans
        .plan(plan_id)
        .unwrap()
        .active_child_order_id()
        .unwrap();
    let filled = session.state.plans.plan(plan_id).unwrap().filled_qty();
    set_urgency_minutes(&mut session, true);
    let events = drive_once(&mut session, &reversal_assessment(5_000));
    assert_eq!(
        session.state.plans.plan(plan_id).unwrap().status(),
        PlanStatus::Paused {
            reason: crate::plans::PauseReason::IntradayDropAcceleration,
        }
    );
    assert!(events
        .iter()
        .any(|event| matches!(event, Event::OrderCanceled { id, .. } if *id == child)));
    assert_eq!(
        session.state.plans.plan(plan_id).unwrap().filled_qty(),
        filled
    );
}

#[test]
fn urgency_paused_plan_requires_own_observation_and_reaffirmed_signal() {
    let mut session = seeded_buy_plan_with_child();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let plan_id = session
        .state
        .plans
        .active_investor_plan(account, &code)
        .unwrap()
        .plan_id();
    let paused = PlanEvent::Paused {
        reason: crate::plans::PauseReason::IntradayDropAcceleration,
        trading_day: 0,
    };
    if session.runtime_driver.is_some() {
        session.apply_plan_events_via_runtime(vec![(plan_id, paused)]);
    } else {
        session.state.plans.apply(plan_id, paused).unwrap();
    }
    set_urgency_minutes(&mut session, false);
    // D3b 件 4 适配：旧管线报价 API 断言段（cursor 生成 Cancel）为
    // session 决策面直调——runtime 等价面=组内报价循环的 paused 前置
    // 分支（d3b3 定向撤单路由实测承载），跳过本段；tick 直改/queue
    // 同理（runtime 下锁步权威+组调度）。
    if session.runtime_driver.is_none() {
        let view = session.build_market_view();
        let mut cursor = session
            .prepare_plan_quotes_for_account(account, &view, &session.state.plans)
            .unwrap();
        let request = session.generate_next_plan_quote(
            &mut cursor,
            &session.state.plans,
            &BTreeSet::new(),
        );
        assert!(
            request.is_some(),
            "paused child still needs a cancellation request"
        );
        assert!(matches!(
            request.unwrap().decision.action,
            crate::plans::QuoteAction::Cancel { .. }
        ));
        assert!(matches!(
            session.state.plans.plan(plan_id).unwrap().status(),
            PlanStatus::Paused { .. }
        ));
    }
    drive_once(&mut session, &reversal_assessment(1_999));
    assert!(matches!(
        session.state.plans.plan(plan_id).unwrap().status(),
        PlanStatus::Paused { .. }
    ));
    if session.runtime_driver.is_none() {
        session.state.tick += 1;
        crate::session::pipeline::queue_npc_for_next_tick(&mut session).unwrap();
    }
    drive_once(&mut session, &reversal_assessment(2_000));
    assert_eq!(
        session.state.plans.plan(plan_id).unwrap().status(),
        PlanStatus::Active
    );
    assert_eq!(
        session.state.plans.plan(plan_id).unwrap().last_resume(),
        Some(crate::plans::ResumeReason::TriggerCleared)
    );
}

#[test]
fn urgency_paused_child_in_no_cancel_window_stays_pending_without_releasing_resources() {
    // D3b 件 4 适配登记：相位=世界 tick 权威（tick 直改即锁步漂移），
    // 断言面绑定旧市场簿（resting_orders——runtime 下单在 desk）；
    // 非撤窗的 Keep/PendingReconsideration 决策由共享 decide_plan_quote
    // 承载，runtime 分支跳过本相位+旧簿用例。
    if crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = seeded_buy_plan_with_child();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let plan_id = session
        .state
        .plans
        .active_investor_plan(account, &code)
        .unwrap()
        .plan_id();
    session
        .state
        .plans
        .apply(
            plan_id,
            PlanEvent::Paused {
                reason: crate::plans::PauseReason::IntradayDropAcceleration,
                trading_day: 0,
            },
        )
        .unwrap();
    session.state.tick =
        session.state.setup.ticks_per_day - session.state.setup.closing_auction_ticks;
    let child = session
        .state
        .plans
        .plan(plan_id)
        .unwrap()
        .active_child_order_id()
        .unwrap();
    let frozen = session.reserved_cash_for_account(account).unwrap();
    let before = session.state.plans.plan(plan_id).unwrap().clone();
    let view = session.build_market_view();
    let mut cursor = session
        .prepare_plan_quotes_for_account(account, &view, &session.state.plans)
        .unwrap();
    let request = session
        .generate_next_plan_quote(&mut cursor, &session.state.plans, &BTreeSet::new())
        .unwrap();
    assert_eq!(
        request.decision.action,
        crate::plans::QuoteAction::Keep { order_id: child }
    );
    assert_eq!(
        request.decision.reason,
        crate::plans::QuoteReason::PendingReconsideration
    );
    assert_eq!(session.state.plans.plan(plan_id).unwrap(), &before);
    assert_eq!(session.reserved_cash_for_account(account).unwrap(), frozen);
    assert!(session.state.markets[&code]
        .resting_orders()
        .iter()
        .any(|order| order.id == child));
}

#[test]
fn urgency_unavailable_personal_risk_does_not_clear_existing_risk_pause() {
    let mut session = seeded_buy_plan_with_child();
    let account = AccountId(1);
    let experience = session
        .state
        .belief_participants
        .get_mut(&account)
        .map(|participant| participant.belief_mut())
        .unwrap()
        .experience_mut();
    experience.reference_equity = None;
    experience.peak_equity = None;
    let code = session.stock_id("000812").unwrap();
    let plan_id = session
        .state
        .plans
        .active_investor_plan(account, &code)
        .unwrap()
        .plan_id();
    session
        .state
        .plans
        .apply(
            plan_id,
            PlanEvent::Paused {
                reason: crate::plans::PauseReason::RiskPressure,
                trading_day: 0,
            },
        )
        .unwrap();
    set_urgency_minutes(&mut session, false);
    let (_, risk) = session.plan_execution_urgency(
        session.state.plans.plan(plan_id).unwrap(),
        Some(0),
        Some(0),
    );
    assert!(matches!(
        risk,
        crate::plans::urgency::risk::RiskUrgencyAssessment::Unavailable { .. }
    ));
    let actions = session.collect_plan_lifecycle_actions(
        account,
        &reversal_assessment(8_000),
        &session.build_market_view(),
        &session.state.plans,
    );
    assert!(
        matches!(actions.as_slice(), [PlanLifecycleAction::Observe { plan_id: observed, .. }] if *observed == plan_id)
    );
}

#[test]
fn urgency_policy_is_required_in_saved_session() {
    let session = probe_session();
    let save = session.save().unwrap();
    let mut json = serde_json::to_value(&save).unwrap();
    assert_eq!(json["urgency_policy"]["policy_version"], 1);
    json.as_object_mut().unwrap().remove("urgency_policy");
    let error = serde_json::from_value::<SaveSlot>(json).unwrap_err();
    assert!(error.to_string().contains("urgency_policy"));
}

#[test]
fn saved_urgency_policy_restores_and_survives_session_clones() {
    let session = probe_session();
    let mut json = serde_json::to_value(session.save().unwrap()).unwrap();
    json["urgency_policy"] = serde_json::json!({
        "policy_version": 1,
        "drop_30min_threshold_bp": -450,
        "drop_1min_threshold_bp": -100,
        "urgent_drawdown_threshold_bp": 2500,
        "patient_confidence_threshold_bp": 3500,
        "urgent_remaining_trading_days": 2,
        "resume_signal_threshold_bp": 2200
    });
    let save = serde_json::from_value::<SaveSlot>(json.clone()).unwrap();
    let restored = GameSession::restore(&save).unwrap();
    assert_eq!(
        serde_json::to_value(restored.state.urgency_policy).unwrap(),
        json["urgency_policy"]
    );
    let cloned = restored.clone_for_tick_shadow().unwrap();
    assert_eq!(
        serde_json::to_value(cloned.state.urgency_policy).unwrap(),
        json["urgency_policy"]
    );
}

#[test]
fn urgency_quote_uses_frozen_policy_instead_of_default() {
    let mut session = probe_session();
    session.state.setup.auction_ticks = 10;
    session.fixture_sync_market_modes_for_test();
    session
        .state
        .plans
        .create(PlanOpen {
            account: AccountId(1),
            code: StockId(0),
            direction: Side::Buy,
            target: PlanTarget::ShareCount(100),
            opinion: PlanOpinion {
                signal_score_bp: 5_000,
                source: OpinionSource::Blended,
            },
            confidence_bp: 8_000,
            urgency: Urgency::Normal,
            horizon_trading_days: 3,
            created_trading_day: 0,
        })
        .unwrap();
    let mut json = serde_json::to_value(session.save().unwrap()).unwrap();
    let mut policy = serde_json::to_value(UrgencyPolicy::default()).unwrap();
    policy["urgent_remaining_trading_days"] = serde_json::json!(2);
    json["urgency_policy"] = policy;
    let save = serde_json::from_value::<SaveSlot>(json).unwrap();
    let restored = GameSession::restore(&save).unwrap();
    let view = restored.build_market_view();
    let mut cursor = restored
        .prepare_plan_quotes_for_account(AccountId(1), &view, &restored.state.plans)
        .unwrap();
    let request = restored
        .generate_next_plan_quote(&mut cursor, &restored.state.plans, &BTreeSet::new())
        .unwrap();
    assert_eq!(
        request.decision.reason,
        crate::plans::QuoteReason::UrgentProtectedLimit
    );
}

#[test]
fn urgency_policy_changes_authoritative_business_hash() {
    let original = probe_session();
    let mut changed = original.clone_for_tick_shadow().unwrap();
    changed.state.urgency_policy.urgent_remaining_trading_days = 2;
    assert_ne!(
        original.business_state_hash().unwrap(),
        changed.business_state_hash().unwrap()
    );
}

#[test]
fn deadline_slice_stops_at_opposite_top_or_observation_and_preserves_risk_sale() {
    for (side, opposite, at_risk, expected) in [
        (Side::Buy, Some(287), false, 287),
        (Side::Sell, Some(283), false, 283),
        (Side::Buy, None, false, 285),
        (Side::Sell, None, false, 285),
        (Side::Sell, Some(283), true, 257),
    ] {
        let mut session = probe_session();
        session.state.setup.config.price_cage_enabled = false;
        let owner = AccountId(1);
        let code = StockId(0);
        let account = session.fixture_account_mut(&owner).unwrap();
        account.fixture_set_cash(Money::from_cents(1_000_000));
        account.fixture_clear_positions();
        account.fixture_insert_position(
            code,
            crate::Position::from_restored_parts(100, 0, 28_500, 0),
        );
        if at_risk {
            let equity = session.account_equity(owner).unwrap();
            session.state.belief_participants.get_mut(&owner).unwrap()
                .belief_mut().experience_mut()
                .observe_equity(Money::from_cents(equity.cents() * 5 / 4)).unwrap();
        }
        session.state.plans.create(PlanOpen {
            account: owner,
            code,
            direction: side,
            target: PlanTarget::ShareCount(100),
            opinion: PlanOpinion {
                signal_score_bp: if side == Side::Buy { 8_000 } else { -8_000 },
                source: OpinionSource::Blended,
            },
            confidence_bp: 8_000,
            urgency: Urgency::Urgent,
            horizon_trading_days: 2,
            created_trading_day: 0,
        }).unwrap();
        let mut market = session.build_market_view();
        let view = market.stocks.get_mut(&code).unwrap();
        match side {
            Side::Buy => view.best_ask = opposite.map(Money::from_cents),
            Side::Sell => view.best_bid = opposite.map(Money::from_cents),
        }
        let mut cursor = session.prepare_plan_quotes_for_account(
            owner, &market, &session.state.plans,
        ).unwrap();
        let request = session.generate_next_plan_quote(
            &mut cursor, &session.state.plans, &BTreeSet::new(),
        ).unwrap();
        assert_eq!(request.decision.action, crate::plans::QuoteAction::Submit {
            price: Money::from_cents(expected),
            qty: 100,
        }, "方向 {side:?}，对手盘 {opposite:?}，风险减仓 {at_risk}");
    }
}

#[test]
fn urgent_plan_quote_applies_price_cage_only_when_enabled_in_continuous_trading() {
    for (auction_ticks, cage_enabled, buy_price, sell_price) in [
        (0, true, 295, 275),
        (0, false, 314, 257),
        (10, true, 314, 257),
    ] {
        for (side, expected) in [(Side::Buy, buy_price), (Side::Sell, sell_price)] {
            let mut session = probe_session();
            session.state.setup.auction_ticks = auction_ticks;
            session.fixture_sync_market_modes_for_test();
            session.state.setup.config.price_cage_enabled = cage_enabled;
            let owner = AccountId(1);
            let code = session.stock_id("000812").unwrap();
            let account = session.fixture_account_mut(&owner).unwrap();
            account.fixture_set_cash(Money::from_cents(1_000_000));
            account.fixture_clear_positions();
            if side == Side::Sell {
                account.fixture_insert_position(
                    code,
                    crate::Position::from_restored_parts(100, 0, 28_500, 0),
                );
            }
            session
                .state
                .plans
                .create(PlanOpen {
                    account: owner,
                    code,
                    direction: side,
                    target: PlanTarget::ShareCount(100),
                    opinion: PlanOpinion {
                        signal_score_bp: 8_000,
                        source: OpinionSource::Blended,
                    },
                    confidence_bp: 8_000,
                    urgency: Urgency::Urgent,
                    horizon_trading_days: 1,
                    created_trading_day: 0,
                })
                .unwrap();
            let market = session.build_market_view();
            let mut cursor = session
                .prepare_plan_quotes_for_account(owner, &market, &session.state.plans)
                .unwrap();
            let request = session
                .generate_next_plan_quote(&mut cursor, &session.state.plans, &BTreeSet::new())
                .unwrap();
            assert_eq!(
                request.decision.action,
                crate::plans::QuoteAction::Submit {
                    price: Money::from_cents(expected),
                    qty: 100,
                },
                "phase={:?}, cage_enabled={cage_enabled}, side={side:?}",
                session.phase()
            );
        }
    }
}

#[test]
fn plan_wake_uses_strategy_cadence_and_its_own_price_threshold() {
    let mut session = probe_session();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let plan_id = session
        .state
        .plans
        .create(PlanOpen {
            account,
            code,
            direction: Side::Buy,
            target: PlanTarget::ShareCount(100),
            opinion: PlanOpinion {
                signal_score_bp: 2_000,
                source: OpinionSource::Blended,
            },
            confidence_bp: 5_000,
            urgency: Urgency::Normal,
            horizon_trading_days: 5,
            created_trading_day: 0,
        })
        .unwrap();
    session
        .state
        .plans
        .record_review(plan_id, 0, Money::from_cents(285), 0)
        .unwrap();
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_strategy(Some(crate::account::StoredStrategy::production(Box::new(
            crate::strategy::BeliefInstitutionStrategy::new(0.05, 100)
                .unwrap()
                .with_institution_style(crate::strategy::InstitutionStyle::Growth),
        ))));
    assert!(!session.active_plan_requires_review(account));

    session.state.setup.auction_ticks = 10;
    session.fixture_sync_market_modes_for_test();
    session.state.tick = session.state.setup.ticks_per_day;
    session.fixture_sync_market_modes_for_test();
    // 本例手动跨日，和真实收盘安装一样同步日内进度的两个起点。
    session.state.day_start_tick = session.state.tick;
    session.state.day_actual_start_tick = session.state.tick;
    session.state.day = 1;
    let date = session.civil_date();
    session
        .civil_clock_mut()
        .end_day(date)
        .expect("首个交易日历结后进入次一真实自然日");
    assert!(!session.active_plan_requires_review(account));
    session
        .state
        .plans
        .record_review(plan_id, 1, Money::from_cents(285), 0)
        .unwrap();
    session.state.tick += 10;
    assert!(!session.active_plan_requires_review(account));
    assert!(!session
        .capture_ready_decision_chain_roots(&[])
        .unwrap()
        .is_empty());
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_strategy(Some(crate::account::StoredStrategy::production(Box::new(
            crate::strategy::BeliefInstitutionStrategy::new(0.05, 100)
                .unwrap()
                .with_institution_style(crate::strategy::InstitutionStyle::DeepValue),
        ))));
    assert!(!session.active_plan_requires_review(account));
    session
        .state
        .markets
        .get_mut(&code)
        .unwrap()
        .fixture_set_last_price(Money::from_cents(291));
    assert!(session.active_plan_requires_review(account));
}

#[test]
fn active_trader_creates_only_a_same_day_plan_after_the_opening_auction() {
    let mut session = probe_session();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let style = crate::strategy::InstitutionStyle::ActiveTrader;
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_strategy(Some(crate::account::StoredStrategy::production(Box::new(
            crate::strategy::BeliefInstitutionStrategy::new(0.05, 100)
                .unwrap()
                .with_institution_style(style),
        ))));
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_set_cash(Money::from_cents(10_000_000));
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_remove_position(&code);
    let profile = crate::strategy::StrategyProfile::Institution(style);
    let mut rng = crate::session::SplitMix64::new(17);
    let analysis =
        crate::strategy::derive_analysis_profile(&profile, account, &mut rng).unwrap();
    assert_eq!(analysis.weights().fundamental_bp(), 0);
    *session
        .state
        .belief_participants
        .get_mut(&account)
        .expect("fixture institution participant exists")
        .belief_mut() = crate::strategy::BeliefBook::new(account, profile, analysis, &mut rng);
    let assessment = BTreeMap::from([(
        code,
        CandidateAssessment::Scored {
            score: crate::plans::SignalScore::new(10_000).unwrap(),
            used_weight_bp: 10_000,
            excluded: Vec::new(),
        },
    )]);
    session.state.setup.auction_ticks = 10;
    session.fixture_sync_market_modes_for_test();
    let market = session.build_market_view();
    assert!(session
        .collect_plan_lifecycle_actions(account, &assessment, &market, &session.state.plans)
        .is_empty());
    assert!(session
        .capture_ready_decision_chain_roots(&[])
        .unwrap()
        .is_empty());
    session.state.tick = 10;
    session.fixture_sync_market_modes_for_test();
    assert_eq!(session.phase(), TradingPhase::Continuous);
    assert!(!session
        .capture_ready_decision_chain_roots(&[])
        .unwrap()
        .is_empty());
    let actions = session.collect_plan_lifecycle_actions(
        account,
        &assessment,
        &market,
        &session.state.plans,
    );
    assert_eq!(
        actions.len(),
        1,
        "active trader should create one intraday plan"
    );
    assert!(
        matches!(actions.as_slice(), [PlanLifecycleAction::Create { open }] if open.horizon_trading_days == 1)
    );
}

#[test]
fn institution_sell_child_respects_personal_order_size() {
    let session = probe_session();
    let personal_size = session.chain_strategy_params(AccountId(1)).order_size;
    let expected_patient_qty = next_routable_sell_qty_for_urgency(
        60_000,
        80_000,
        u64::from(personal_size),
        Urgency::Patient,
        session.state.setup.config.lot_size,
        1_000_000,
    )
    .expect("DeepValue 机构耐心派发应有合法小单");
    let events = route_sell_plan(80_000, 60_000, 1_000);
    assert!(
        events.iter().any(|event| matches!(event,
            Event::OrderAccepted { account: AccountId(1), remaining_qty, .. }
                if *remaining_qty == expected_patient_qty
        )),
        "DeepValue 个人规模 {personal_size}（耐心派发小单 {expected_patient_qty}），实际事件 {events:?}"
    );
}

#[test]
fn partial_sell_plan_does_not_split_or_include_the_odd_lot_remainder() {
    let events = route_sell_plan(25_500, 25_491, 100_000);

    assert!(
        events.iter().any(|event| matches!(
            event,
            Event::OrderAccepted { account, remaining_qty, .. }
                if *account == AccountId(1) && *remaining_qty == 25_400
        )),
        "a partial A-share sell must route only whole board lots: {events:?}"
    );
}

#[test]
fn full_sell_plan_exits_the_available_odd_lot_in_one_order() {
    let events = route_sell_plan(25_491, 25_491, 100_000);

    assert!(
        events.iter().any(|event| matches!(
            event,
            Event::OrderAccepted { account, remaining_qty, .. }
                if *account == AccountId(1) && *remaining_qty == 25_491
        )),
        "a complete sellable odd lot must be routed in the one permitted sell order: {events:?}"
    );
}

#[test]
fn sub_board_lot_buy_strategy_size_has_no_routable_child() {
    assert_eq!(
        next_routable_buy_qty(1_000, 99, 100, 1_000_000),
        None,
        "an explicit sub-lot strategy size must not be silently enlarged to one board lot"
    );
}

#[test]
fn plan_buy_child_scales_down_for_patient_accumulation_and_up_for_urgent_markup() {
    assert_eq!(
        next_routable_buy_qty_for_urgency(10_000, 1_200, Urgency::Patient, 100, 1_000_000),
        Some(300),
        "耐心吸筹应拆成 1/4 小单，避免引起大幅波动"
    );
    assert_eq!(
        next_routable_buy_qty_for_urgency(10_000, 200, Urgency::Patient, 100, 1_000_000),
        Some(100),
        "拆小单后至少保留 1 手"
    );
    assert_eq!(
        next_routable_buy_qty_for_urgency(10_000, 99, Urgency::Patient, 100, 1_000_000),
        None,
        "显式不足一手的策略规模不得静默放大"
    );
    assert_eq!(
        next_routable_buy_qty_for_urgency(10_000, 1_200, Urgency::Normal, 100, 1_000_000),
        Some(600),
        "常规建仓按 1/2 中单分批推进"
    );
    assert_eq!(
        next_routable_buy_qty_for_urgency(10_000, 1_200, Urgency::Urgent, 100, 1_000_000),
        Some(1_200),
        "急迫拉升使用完整子单上限形成脉冲（4 倍于吸筹小单）"
    );
}

#[test]
fn plan_sell_child_scales_down_for_patient_distribution_and_up_for_urgent_dump() {
    assert_eq!(
        next_routable_sell_qty_for_urgency(
            10_000,
            10_000,
            1_200,
            Urgency::Patient,
            100,
            1_000_000
        ),
        Some(300),
        "耐心派发应拆成 1/4 小单，避免砸崩股价"
    );
    assert_eq!(
        next_routable_sell_qty_for_urgency(
            10_000,
            10_000,
            200,
            Urgency::Patient,
            100,
            1_000_000
        ),
        Some(100),
        "拆小单后至少保留 1 手"
    );
    assert_eq!(
        next_routable_sell_qty_for_urgency(50, 50, 1_200, Urgency::Patient, 100, 1_000_000),
        Some(50),
        "清仓零股仍可一次性卖出"
    );
    assert_eq!(
        next_routable_sell_qty_for_urgency(
            10_000,
            10_000,
            1_200,
            Urgency::Normal,
            100,
            1_000_000
        ),
        Some(600),
        "常规减仓按 1/2 中单分批派发"
    );
    assert_eq!(
        next_routable_sell_qty_for_urgency(
            10_000,
            10_000,
            1_200,
            Urgency::Urgent,
            100,
            1_000_000
        ),
        Some(1_200),
        "急迫出逃/砸盘使用完整子单上限形成脉冲"
    );
}

#[test]
fn sub_board_lot_buy_plan_does_not_submit_or_advance_a_parent() {
    let mut session = probe_session();
    let owner = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    session
        .fixture_account_mut(&owner)
        .unwrap()
        .fixture_set_strategy(Some(crate::account::StoredStrategy::production(Box::new(
            crate::strategy::BeliefInstitutionStrategy::new(0.05, 99)
                .expect("strategy permits an explicit sub-board-lot size"),
        ))));
    let owner_account = session
        .fixture_account_mut(&owner)
        .expect("fixture owner must exist");
    owner_account.fixture_set_cash(Money::from_cents(1_000_000));
    owner_account.fixture_clear_positions();
    let plan_id = session
        .state
        .plans
        .create(PlanOpen {
            account: owner,
            code,
            direction: Side::Buy,
            target: PlanTarget::ShareCount(1_000),
            opinion: PlanOpinion {
                signal_score_bp: 8_000,
                source: OpinionSource::Blended,
            },
            confidence_bp: 8_000,
            urgency: Urgency::Normal,
            horizon_trading_days: 5,
            created_trading_day: u64::from(session.state.day),
        })
        .unwrap();
    let plans = std::mem::take(&mut session.state.plans);
    let view = session.build_market_view();
    let mut operations = PlanChainOperationBatch::empty();

    let observation: &GameSession = &session;
    if let Some(cursor) = observation.prepare_plan_quotes_for_account(owner, &view, &plans) {
        operations.push_quote_plans(cursor);
    }
    session.state.plans = plans;
    let events =
        crate::session::pipeline::commit_injected_plan_roots_for_test(&mut session, operations);

    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::OrderAccepted { .. } | Event::Trade { .. })),
        "a 99-share strategy must not emit an order or trade event"
    );
    assert!(session.state.markets[&code]
        .resting_orders_for(owner)
        .is_empty());
    assert!(session
        .state
        .plans
        .plan(plan_id)
        .unwrap()
        .execution()
        .is_none());
    let plan = session.state.plans.plan(plan_id).unwrap();
    assert_eq!(plan.filled_qty(), 0);
    assert!(plan.active_child_order_id().is_none());
}

#[test]
fn buy_allocation_request_reserves_only_the_next_routable_child() {
    // A long-lived plan may represent more shares than its account could buy in one
    // order. Its allocation input must reserve the next routable child, not the entire
    // remaining parent target; otherwise a valid affordable child is never considered.
    let config = crate::config::GameConfig::proposed_defaults();
    let request = buy_allocation_request(
        &config,
        PlanId {
            owner: AccountId(1),
            sequence: 0,
        },
        StockId(0),
        8_000,
        Money::from_cents(2_000),
        1_000_000,
        1_000,
        Urgency::Urgent,
        100,
        1_000_000,
    )
    .expect("one board-lot child is routable");

    assert_eq!(request.requested_cash, Money::from_cents(2_000_000));
    let authoritative_reservation =
        buy_order_reservation(&config, Money::from_cents(2_000), 1_000, Money::ZERO)
            .expect("test fee schedule is valid");
    assert_eq!(
        request
            .requested_cash
            .add(request.fee_reserve)
            .expect("test totals fit Money"),
        authoritative_reservation,
        "allocation splits the authoritative total reservation into gross and fee"
    );
    let cash = authoritative_reservation
        .add(authoritative_reservation)
        .expect("test cash fits Money");
    let full_parent_reservation =
        buy_order_reservation(&config, Money::from_cents(2_000), 1_000_000, Money::ZERO)
            .expect("test parent reservation fits Money");
    assert!(
        full_parent_reservation > cash,
        "the regression needs a parent that is unaffordable as one fictitious order"
    );
    let allocation = allocate_soft_budgets(
        &AllocationFunds {
            cash,
            frozen_cash: Money::ZERO,
        },
        &[request],
    )
    .expect("the exact authoritative reservation is affordable");
    assert_eq!(
        allocation.grants[0].allocated_cash, authoritative_reservation,
        "available cash funds the next child and its actual fees"
    );
    assert_eq!(allocation.grants[0].constraint, None);
    assert!(
        allocation.total_allocated <= allocation.available_cash,
        "soft budgets never exceed authoritative available cash"
    );
}

#[test]
fn unfinished_buy_plan_with_less_cash_than_its_fee_receives_zero_budget() {
    let mut session = probe_session();
    let owner = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let plan_id = session
        .state
        .plans
        .create(PlanOpen {
            account: owner,
            code,
            direction: Side::Buy,
            target: PlanTarget::ShareCount(1_000_000),
            opinion: PlanOpinion {
                signal_score_bp: 8_000,
                source: OpinionSource::Blended,
            },
            confidence_bp: 8_000,
            urgency: Urgency::Normal,
            horizon_trading_days: 5,
            created_trading_day: u64::from(session.state.day),
        })
        .unwrap();
    let view = session.build_market_view();
    for cash_cents in [400, 0] {
        session
            .fixture_account_mut(&owner)
            .unwrap()
            .fixture_set_cash(Money::from_cents(cash_cents));

        let cursor = session
            .prepare_plan_quotes_for_account(owner, &view, &session.state.plans)
            .expect("an unfinished plan still receives an observation");
        let allocation = cursor.grants.expect("the buy plan requested a budget");

        assert_eq!(allocation.total_allocated, Money::ZERO);
        assert_eq!(allocation.grants.len(), 1);
        assert_eq!(allocation.grants[0].plan_id, plan_id);
        assert_eq!(allocation.grants[0].allocated_cash, Money::ZERO);
        assert_eq!(
            allocation.grants[0].constraint,
            Some(crate::plans::AllocationConstraint::InsufficientAvailableCash)
        );
        assert_eq!(session.state.plans.plan(plan_id).unwrap().filled_qty(), 0);
    }
}

#[test]
fn unaffordable_parent_target_routes_its_affordable_next_buy_child() {
    let mut session = probe_session();
    let owner = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    // Enter the call auction: an empty book is explicitly represented as a two-sided
    // protected quote, so the test exercises the actual submit route rather than a wait.
    session.state.setup.auction_ticks = 10;
    session.fixture_sync_market_modes_for_test();
    let owner_account = session
        .fixture_account_mut(&owner)
        .expect("fixture owner must exist");
    owner_account.fixture_set_cash(Money::from_cents(1_000_000));
    // `probe_session` assigns the institution a deterministic random float position.
    // Clear it to isolate cash budgeting from position valuation and T+1 state.
    owner_account.fixture_clear_positions();
    assert!(owner_account.positions().is_empty());
    let parent_qty = 1_000_000;
    let code_str = session
        .state
        .stocks
        .code(code)
        .expect("fixture stock must be cataloged");
    let stock = session
        .state
        .setup
        .stocks
        .iter()
        .find(|stock| stock.code.0 == *code_str)
        .expect("fixture stock must exist");
    // AccountId(1) 为 DeepValue 机构，评估紧迫度为 Patient，收集筹码拆为 1/4 小单。
    let child_qty = next_routable_buy_qty_for_urgency(
        parent_qty,
        u64::from(session.chain_strategy_params(owner).order_size),
        Urgency::Patient,
        session.state.setup.config.lot_size,
        stock.category.max_order_qty(false),
    )
    .expect("fixture parent must have one routable child");
    let child_reservation = buy_order_reservation(
        &session.state.setup.config,
        session.state.markets[&code].up_stop().unwrap(),
        child_qty,
        Money::ZERO,
    )
    .unwrap();
    let parent_reservation = buy_order_reservation(
        &session.state.setup.config,
        session.state.markets[&code].up_stop().unwrap(),
        parent_qty,
        Money::ZERO,
    )
    .unwrap();
    let cash = session.state.accounts[&owner].cash();
    let equity = session.account_equity(owner).unwrap();
    assert_eq!(
        equity, cash,
        "cash-only fixture must have no hidden position equity"
    );
    assert!(parent_reservation > cash);
    assert!(
        child_reservation <= cash,
        "available cash must cover the real child reservation"
    );
    session
        .state
        .plans
        .create(PlanOpen {
            account: owner,
            code,
            direction: Side::Buy,
            target: PlanTarget::ShareCount(parent_qty),
            opinion: PlanOpinion {
                signal_score_bp: 8_000,
                source: OpinionSource::Blended,
            },
            confidence_bp: 8_000,
            urgency: Urgency::Normal,
            horizon_trading_days: 5,
            created_trading_day: u64::from(session.state.day),
        })
        .unwrap();
    let plans = std::mem::take(&mut session.state.plans);
    let view = session.build_market_view();
    let mut operations = PlanChainOperationBatch::empty();

    let observation: &GameSession = &session;
    if let Some(cursor) = observation.prepare_plan_quotes_for_account(owner, &view, &plans) {
        operations.push_quote_plans(cursor);
    }
    session.state.plans = plans;
    let events =
        crate::session::pipeline::commit_injected_plan_roots_for_test(&mut session, operations);

    assert!(
        events.iter().any(|event| matches!(
            event,
            Event::OrderAccepted { account, remaining_qty, .. }
                if *account == owner && *remaining_qty == child_qty
        )),
        "可负担的子单必须进入 AccountValidation/StockProcessing：{events:?}"
    );
    assert!(
        session
            .state
            .plans
            .active_investor_plan(owner, &code)
            .and_then(|plan| plan.active_child_order_id())
            .is_some(),
        "the accepted child must be linked to its plan execution leg"
    );
    assert!(
        session.reserved_cash_for_account(owner).unwrap()
            <= session.state.accounts[&owner].cash(),
        "the actual child reservation remains within authoritative cash"
    );
}

#[test]
fn observation_clock_maps_session_boundaries_and_compressed_days() {
    let mut setup = probe_session().save().expect("healthy save").setup;
    setup.ticks_per_day = 15_300;
    setup.auction_ticks = 900;
    setup.closing_auction_ticks = 180;
    let mut session = GameSession::new(setup, 42).unwrap();
    for (tick, seconds) in [
        (0, 33_300),
        (300, 33_600),
        (600, 33_900),
        (900, 34_200),
        (8_099, 41_399),
        (8_100, 46_800),
        (15_120, 53_820),
        (15_300, 54_000),
    ] {
        session.state.tick = tick;
        session.fixture_sync_market_modes_for_test();
        assert_eq!(session.chain_observation_instant().second_of_day(), seconds);
    }
    let mut setup = session.save().expect("healthy save").setup;
    setup.ticks_per_day = 240;
    setup.auction_ticks = 0;
    setup.closing_auction_ticks = 0;
    let mut session = GameSession::new(setup, 42).unwrap();
    for (tick, seconds) in [(119, 41_340), (120, 46_800), (121, 46_860), (240, 54_000)] {
        session.state.tick = tick;
        session.fixture_sync_market_modes_for_test();
        assert_eq!(session.chain_observation_instant().second_of_day(), seconds);
    }
}

#[test]
fn decision_observations_include_lunch_without_advancing_market_minutes() {
    let mut setup = probe_session().save().expect("healthy save").setup;
    setup.ticks_per_day = 15_300;
    setup.auction_ticks = 900;
    setup.closing_auction_ticks = 180;
    let mut session = GameSession::new(setup, 42).unwrap();
    session.state.tick = 8_099;
    session.fixture_sync_market_modes_for_test();
    crate::session::pipeline::queue_npc_for_next_tick(&mut session).unwrap();
    let before = session.chain_observation_instant();
    let market_before = session.current_market_minute();
    let _ = session.run_decision_chain(&[AccountId(1)]);

    session.step().expect("healthy step");
    let _ = session.run_decision_chain(&[AccountId(1)]);

    let after = session.chain_observation_instant();
    assert_eq!(before.second_of_day(), 11 * 3600 + 29 * 60 + 59);
    assert_eq!(after.second_of_day(), 13 * 3600);
    assert_eq!(after.second_of_day() - before.second_of_day(), 5_401);
    assert_eq!(session.current_market_minute() - market_before, 0);
    #[cfg(feature = "simulation-diagnostics")]
    {
        let decisions: Vec<_> = session.causal_facts().iter().filter(|fact| {
            matches!(fact.kind, crate::diagnostics::causal::CausalFactKind::Decision { account } if account == AccountId(1))
        }).collect();
        assert!(decisions.len() >= 2);
        assert_eq!(decisions.first().unwrap().time.civil, before);
        assert_eq!(decisions.last().unwrap().time.civil, after);
    }
}

#[test]
fn decision_chain_generates_a_candidate_without_routing_it() {
    let mut session = probe_session();
    force_attention(&mut session, AccountId(1));
    let mut events = Vec::new();
    session.seed_order_for_test(
        AccountId(0),
        Intent::PlaceLimit {
            code: session.stock_id("000812").unwrap(),
            side: Side::Buy,
            price: LimitPrice::Fixed(Money::from_cents(280)),
            qty: 100,
        },
        &mut events,
    );
    let next_order_id = session.state.next_order_id;
    let resting_before = session
        .state
        .markets
        .values()
        .map(Market::resting_order_count)
        .sum::<usize>();

    let batch = session.run_decision_chain(&[AccountId(1)]);

    assert_eq!(batch.len(), 2);
    assert_eq!(session.state.next_order_id, next_order_id);
    assert_eq!(
        session
            .state
            .markets
            .values()
            .map(Market::resting_order_count)
            .sum::<usize>(),
        resting_before
    );
}

#[test]
fn generation_preserves_plan_facts_across_a_decision_chain_run() {
    let mut session = seeded_buy_plan_with_child();
    let plan_id = session
        .state
        .plans
        .active_investor_plan(AccountId(1), &session.stock_id("000812").unwrap())
        .unwrap()
        .plan_id();
    let plans = serde_json::to_value(&session.state.plans).unwrap();
    let identities = (session.state.next_order_id, session.state.seq);

    let _batch = session.run_decision_chain(&[AccountId(1)]);

    assert_eq!(serde_json::to_value(&session.state.plans).unwrap(), plans);
    assert_eq!((session.state.next_order_id, session.state.seq), identities);
    assert_eq!(
        session.state.plans.plan(plan_id).unwrap().filled_qty(),
        0,
        "决策链生成不得伪造未路由的成交进度"
    );
}

use super::*;
use crate::session::plan_execution::PlanRouteOutcome;

#[test]
fn plan_root_owns_its_personal_state_until_the_private_candidate_installs_it() {
    let mut session = probe_session();
    let account = AccountId(1);
    let market = session.build_market_view();
    let paths = session.market_price_path_observations().unwrap();
    let technical = session.build_chain_technical_observations().unwrap();
    let now = session.chain_observation_instant();
    let exposed = session.chain_exposed_stocks(now);
    let mut operations = PlanChainOperationBatch::empty();
    let snapshot = RootReadContext::capture(&session).unwrap();
    let mut personal = PlanPersonalState::take(&mut session, account);

    let diagnostics = InstitutionDecisionRoot::observe_personal(
        &snapshot,
        account,
        &mut personal,
        &market,
        &paths,
        &technical,
        now,
        &exposed,
        &snapshot.plans,
        &mut operations,
    );

    assert!(session.state.npc_attention.get(&account).is_none());
    assert!(session
        .state
        .belief_participants
        .get(&account)
        .map(|participant| participant.watchlist())
        .is_none());
    assert!(session
        .state
        .belief_participants
        .get(&account)
        .map(|participant| participant.price_memory())
        .is_none());
    assert!(!session.state.belief_participants.contains_key(&account));
    assert!(session
        .state
        .belief_participants
        .get(&account)
        .map(|participant| participant.belief())
        .is_none());
    assert!(!operations.is_empty());
    personal.install(&mut session, account);
    #[cfg(feature = "simulation-diagnostics")]
    {
        let plans = session.state.plans.clone();
        session
            .record_plan_root_diagnostics(account, diagnostics, &plans)
            .unwrap();
    }
    #[cfg(not(feature = "simulation-diagnostics"))]
    let _ = diagnostics;
    assert!(session.state.npc_attention.get(&account).is_some());
    assert!(session
        .state
        .belief_participants
        .get(&account)
        .map(|participant| participant.watchlist())
        .is_some());
    assert!(session
        .state
        .belief_participants
        .get(&account)
        .map(|participant| participant.price_memory())
        .is_some());
    assert!(session.state.belief_participants.contains_key(&account));
    assert!(session
        .state
        .belief_participants
        .get(&account)
        .map(|participant| participant.belief())
        .is_some());
}

#[test]
fn live_plan_without_position_or_belief_still_enters_root_observation() {
    let mut session = probe_session();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    session
        .fixture_account_mut(&account)
        .expect("institution account exists")
        .fixture_remove_position(&code);
    let held = session.state.accounts[&account]
        .positions()
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>();
    assert!(held.is_empty());
    assert!(session.state.belief_participants[&account]
        .belief()
        .entry(&code)
        .is_none());
    session
        .state
        .plans
        .create(PlanOpen {
            account,
            code,
            direction: Side::Buy,
            target: PlanTarget::ShareCount(100),
            opinion: PlanOpinion {
                signal_score_bp: 5_000,
                source: OpinionSource::Blended,
            },
            confidence_bp: 8_000,
            urgency: Urgency::Normal,
            horizon_trading_days: 5,
            created_trading_day: u64::from(session.state.day),
        })
        .unwrap();
    let candidates = root_candidate_codes(
        account,
        &held,
        session.state.belief_participants[&account].watchlist(),
        &session.state.plans,
        None,
    );
    assert_eq!(candidates, BTreeSet::from([code]));
}

#[test]
fn root_observation_rejects_tick_minute_and_phase_clock_mismatches() {
    let session = probe_session();
    for (tick, minute, phase) in [
        (
            session.state.tick + 1,
            session.current_market_minute(),
            session.phase(),
        ),
        (
            session.state.tick,
            session.current_market_minute() + 1,
            session.phase(),
        ),
        (
            session.state.tick,
            session.current_market_minute(),
            TradingPhase::ClosingAuction,
        ),
    ] {
        assert!(
            tick != session.state.tick
                || minute != session.current_market_minute()
                || phase != session.phase()
        );
        let mut market = session.build_market_view();
        market.tick = tick;
        market.market_minute = minute;
        let snapshot = crate::session::pipeline::DecisionSnapshot::new(
            tick,
            1,
            phase,
            minute,
            market,
            None,
            vec![],
            BTreeMap::new(),
        )
        .unwrap();
        assert!(
            matches!(session.capture_decision_chain_roots(&[], &snapshot), Err(StepFatal::InvariantViolation { description, location }) if description == "计划链的 SealAllocationSnapshot 观察时钟与 tick 不一致" && location == "decision_chain::capture_decision_chain_roots")
        );
    }
}

#[test]
fn shared_root_context_keeps_own_facts_when_account_execution_order_changes() {
    let mut setup = probe_session().state.setup.clone();
    setup.npcs.inst_count = 2;
    let mut forward = GameSession::new(setup.clone(), 42).unwrap();
    let mut reverse = GameSession::new(setup, 42).unwrap();
    let observations =
        DecisionChainObservation::capture_for_roots(&forward, forward.build_market_view())
            .unwrap();
    let context = RootReadContext::capture(&forward).unwrap();
    let expected_equities =
        [AccountId(1), AccountId(2)].map(|id| forward.account_equity(id).unwrap());
    forward
        .fixture_account_mut(&AccountId(1))
        .unwrap()
        .fixture_set_cash(Money::from_cents(1));
    let observe = |session: &mut GameSession, ids: [AccountId; 2]| {
        ids.into_iter()
            .map(|id| {
                let personal = PlanPersonalState::take(session, id);
                let (_, personal, operations, _) =
                    InstitutionDecisionRoot::new(id, personal).observe(&context, &observations);
                assert_eq!(
                    personal.belief.experience().reference_equity,
                    Some(expected_equities[id.0 as usize - 1])
                );
                assert_eq!(operations.len(), 2);
                (
                    id,
                    serde_json::to_value((
                        &personal.belief,
                        &personal.information,
                        &personal.watchlist,
                        &personal.price_memory,
                    ))
                    .unwrap(),
                )
            })
            .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(
        observe(&mut forward, [AccountId(1), AccountId(2)]),
        observe(&mut reverse, [AccountId(2), AccountId(1)])
    );
}

#[test]
fn technical_observation_uses_bounded_recent_samples_with_full_valid_count() {
    let mut session = probe_session();
    let code = *session.state.candle_book.histories().keys().next().unwrap();
    let template = session.state.candle_book.histories()[&code][0].clone();
    let all = (0..6_000)
        .map(|day| DailyCandle {
            time: i64::from(day) * 86_400,
            volume: if day % 5 == 0 { 0 } else { 100 },
            ..template.clone()
        })
        .collect::<Vec<_>>();
    let full_bars = all
        .iter()
        .enumerate()
        .map(|(day, candle)| TechnicalDailyInput {
            trading_day: day as u32,
            high: candle.high,
            low: candle.low,
            close: candle.close,
            volume: candle.volume,
        })
        .collect::<Vec<_>>();
    let reference = build_technical_observation(&full_bars, 6_000).unwrap();
    session.state.candle_book.replace_history(code, all.into());

    let observed = session.build_chain_technical_observations().unwrap();

    assert_eq!(observed[&code], reference);
    assert_eq!(observed[&code].valid_sample_count, 4_800);
}

/// 公共场景：真实链路跑出一个带在途子单的 Buy 计划（DeepValue 机构在
/// 低价股上信念看多 → 计划 + Patient 子单挂在玩家买一上方）。
fn seeded_buy_plan_with_child() -> GameSession {
    seeded_buy_plan_with_child_events().0
}

fn seeded_buy_plan_with_child_events() -> (GameSession, Vec<Event>) {
    seeded_buy_plan_with_child_and_shares(0)
}

fn seeded_buy_plan_with_child_and_shares(player_shares: u32) -> (GameSession, Vec<Event>) {
    let mut session = probe_session();
    if player_shares > 0 {
        let code = session.stock_id("000812").unwrap();
        session
            .fixture_account_mut(&AccountId(0))
            .unwrap()
            .grant_position(code, u64::from(player_shares), Money::from_cents(285))
            .unwrap();
    }
    let mut seed_events = Vec::new();
    session.seed_order_for_test(
        AccountId(0),
        Intent::PlaceLimit {
            code: session.stock_id("000812").unwrap(),
            side: Side::Buy,
            price: LimitPrice::Fixed(Money::from_cents(280)),
            qty: 100,
        },
        &mut seed_events,
    );
    crate::session::pipeline::queue_npc_for_next_tick(&mut session).unwrap();
    // (a) 形态适配（Sol 三审裁定：多拍+逐拍 force，不加生产 Continue
    // 触发面）：runtime 下迁移种子自**第二拍**决策快照起可见（首拍
    // 决策读上一收束点空簿），belief 子单在后续拍挂出；旧管线首拍即
    // 满足（循环首轮 break，行为不变——force 仍走旧镜像路径）。
    let mut events = Vec::new();
    for _round in 0..6 {
        if session.runtime_driver.is_some() {
            session.force_due_via_runtime(&[AccountId(1)], session.state.tick + 1);
        } else {
            force_attention(&mut session, AccountId(1));
        }
        events = session.step().expect("healthy step");
        let in_flight = session
            .state
            .plans
            .active_investor_plan(AccountId(1), &session.stock_id("000812").unwrap())
            .and_then(|plan| plan.active_child_order_id())
            .is_some();
        if in_flight {
            break;
        }
    }
    // 场景断言：计划 + 在途子单确实就位（后续测试依赖）。
    let plans = session.investor_plans_debug();
    assert!(
        plans.iter().any(|(account, code, direction, ..)| {
            account == &AccountId(1)
                && *code == session.stock_id("000812").unwrap()
                && direction == &Side::Buy
        }),
        "seed scenario must produce the institution buy plan: {plans:?}"
    );
    assert!(
        session
            .state
            .plans
            .active_investor_plan(AccountId(1), &session.stock_id("000812").unwrap())
            .and_then(|plan| plan.active_child_order_id())
            .is_some(),
        "seed scenario must leave an in-flight child order"
    );
    (session, events)
}

#[test]
fn plan_identity_live_join_rebuild_keeps_original_child_and_resources() {
    let mut session = seeded_buy_plan_with_child();
    let code = session.stock_id("000812").unwrap();
    let before = session
        .state
        .plans
        .active_investor_plan(AccountId(1), &code)
        .unwrap()
        .clone();
    let child = before.active_child_order_id().unwrap();
    let cash_before: i128 = session
        .account_roster()
        .into_iter()
        .map(|owner| i128::from(session.account(owner).unwrap().cash().cents()))
        .sum();
    session.runtime_group_count = 3;
    let member = session
        .join_market(
            crate::session::OpaqueSubjectId::new("plan-identity-live-join".to_owned()).unwrap(),
            false,
        )
        .unwrap();
    let events = session.step().expect("join后的真实native重建与步进");
    let after = session.state.plans.plan(before.plan_id()).unwrap();
    assert_eq!(
        after.active_child_order_id(),
        Some(child),
        "原child不能被丢票后重复报价替换"
    );
    assert_eq!(
        after.active_child_remaining_qty(),
        before.active_child_remaining_qty()
    );
    assert_eq!(after.filled_qty(), before.filled_qty());
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::OrderAccepted { id, .. } if *id == child)),
        "重建不重发Accepted"
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::Trade { .. })),
        "fixture没有卖向对手单"
    );
    let cash_after: i128 = session
        .account_roster()
        .into_iter()
        .map(|owner| i128::from(session.account(owner).unwrap().cash().cents()))
        .sum();
    assert_eq!(
        cash_after,
        cash_before + i128::from(member.admission_funding.external_cash.cents()),
        "重建不补扣补退资金"
    );
}

#[test]
fn plan_identity_partial_child_live_join_keeps_fills_fees_and_cancel_reference() {
    let (mut session, _) = seeded_buy_plan_with_child_and_shares(100);
    let code = session.stock_id("000812").unwrap();
    session
        .runtime_driver
        .as_mut()
        .unwrap()
        .get_mut()
        .unwrap()
        .defer_due_for_test_at(&[AccountId(1)], u64::MAX);
    // 去掉用于引出机构报价的玩家原买单，避免既有自成交保护挡住玩家卖单。
    for order in session.player_working_orders() {
        session
            .enqueue_player_intent(
                AccountId(0),
                Intent::Cancel {
                    code: order.code,
                    id: OrderId(order.id),
                },
            )
            .unwrap();
    }
    let cancelled_seed = session.step().unwrap();
    assert!(cancelled_seed
        .iter()
        .any(|event| matches!(event, Event::OrderCanceled { .. })));
    let original = session
        .state
        .plans
        .active_investor_plan(AccountId(1), &code)
        .unwrap()
        .clone();
    let child = original.active_child_order_id().unwrap();
    let price = original.execution().unwrap().limit_price();
    assert!(original.active_child_remaining_qty().unwrap() > 100);
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Sell,
                price: LimitPrice::Fixed(price),
                qty: 100,
            },
        )
        .unwrap();
    let events = session.step().unwrap();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Trade { qty: 100, .. })),
        "原child真实部分成交：{events:?}"
    );
    let partial = session
        .state
        .plans
        .plan(original.plan_id())
        .unwrap()
        .clone();
    assert_eq!(partial.filled_qty(), original.filled_qty() + 100);
    assert_eq!(partial.active_child_order_id(), Some(child));
    let ledger_before = session.project_live_envelopes().unwrap();
    let previous_epoch = session.runtime_authority_epoch;
    let previous_identity = std::sync::Arc::clone(&session.runtime_authority_identity);
    session.runtime_group_count = 3;
    session
        .join_market(
            OpaqueSubjectId::new("partial-child-join".to_owned()).unwrap(),
            false,
        )
        .unwrap();
    // join 已完整安装新 runtime authority；只推迟组权威注意力，隔离恢复与自然复审。
    assert_eq!(
        session.runtime_authority_epoch,
        previous_epoch
            .checked_add(1)
            .expect("authority epoch 未耗尽")
    );
    assert!(std::sync::Arc::ptr_eq(
        &previous_identity,
        &session.runtime_authority_identity
    ));
    let mut runtime_driver = session
        .runtime_driver_for_test()
        .expect("join 后的新 runtime authority")
        .lock()
        .expect("新 runtime authority 锁未中毒");
    assert_eq!(runtime_driver.world_committed_tick(), session.tick());
    runtime_driver.defer_due_for_test_at(&[AccountId(1)], u64::MAX);
    drop(runtime_driver);
    let rebuilt_events = session.step().expect("部分成交child换组重建");
    assert!(!rebuilt_events
        .iter()
        .any(|event| matches!(event, Event::OrderAccepted { id, .. } if *id == child)));
    assert_eq!(
        session.state.plans.plan(original.plan_id()).unwrap(),
        &partial
    );
    let ledger_after = session.project_live_envelopes().unwrap();
    assert_eq!(
        ledger_after, ledger_before,
        "原child的purse/费用/数量事实不重算、不重放"
    );
    let cancelled = drive_once(&mut session, &reversal_assessment(0));
    assert!(
        cancelled
            .iter()
            .any(|event| matches!(event, Event::OrderCanceled { id, .. } if *id == child)),
        "恢复票必须支持原OrderId撤单"
    );
    assert_eq!(
        session
            .state
            .plans
            .plan(original.plan_id())
            .unwrap()
            .active_child_order_id(),
        None
    );
    assert_eq!(
        session
            .state
            .plans
            .plan(original.plan_id())
            .unwrap()
            .filled_qty(),
        partial.filled_qty()
    );
}

fn reversal_assessment(score_bp: i32) -> BTreeMap<StockId, CandidateAssessment> {
    let score = crate::plans::SignalScore::new(score_bp)
        .expect("test scores stay within the -10000..=10000 contract");
    BTreeMap::from([(
        StockId(0),
        CandidateAssessment::Scored {
            score,
            used_weight_bp: 10_000,
            excluded: Vec::new(),
        },
    )])
}

#[test]
fn shrinking_a_live_child_below_its_remaining_exposure_requests_cancellation() {
    let mut session = seeded_buy_plan_with_child();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let plan = session
        .state
        .plans
        .active_investor_plan(account, &code)
        .unwrap();
    let leg = plan
        .execution()
        .expect("seeded plan carries an execution leg");
    let child_id = plan.active_child_order_id().unwrap();
    let child_exposure = plan.filled_qty() + leg.active_child_remaining_qty().unwrap();
    let market = session.build_market_view();
    let matching = (1..=10_000).find_map(|score| {
        let actions = session.collect_plan_lifecycle_actions(
            account,
            &reversal_assessment(score),
            &market,
            &session.state.plans,
        );
        actions.into_iter().find_map(|action| match action {
            PlanLifecycleAction::Restructure {
                child_order_id: Some(order_id),
                terminating: false,
                revision,
                ..
            } if order_id == child_id
                && matches!(revision.target, PlanTarget::ShareCount(target) if target >= plan.filled_qty() && target < child_exposure) =>
            {
                Some((score, revision))
            }
            _ => None,
        })
    });
    let (score, revision) = matching
        .expect("a smaller same-direction target must cancel the live child before revision");
    let events = drive_once(&mut session, &reversal_assessment(score));
    assert!(events.iter().any(|event| matches!(
        event,
        Event::OrderCanceled { id, .. } if *id == child_id
    )));
    let current = session
        .state
        .plans
        .active_investor_plan(account, &code)
        .unwrap();
    assert_eq!(current.target(), revision.target);
    assert_eq!(current.active_child_order_id(), None);

    assert!(!session.state.markets[&code]
        .resting_orders_for(account)
        .iter()
        .any(|order| order.id == child_id));
}

#[test]
fn filled_child_cancel_failure_reconsiders_the_live_plan() {
    // D3b 件 4 适配登记：本用例驱动旧管线 adaptive 续行链
    //（PlanContinuationDomain/yield/resume_adaptive——撤单拒收回执的
    // 重议路径）；runtime 下该事件面为旧管线专有（D5 登记域），组内
    // 拒收回执消费面未迁移——runtime 分支跳过，等价面随 D5 拒收回执
    // 域收口时补。
    if crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = seeded_buy_plan_with_child();
    let account = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    let plan = session
        .state
        .plans
        .active_investor_plan(account, &code)
        .unwrap();
    let leg = plan
        .execution()
        .expect("seeded plan carries an execution leg");
    let child_id = plan.active_child_order_id().unwrap();
    let child_remaining = leg.active_child_remaining_qty().unwrap();
    let exposure = plan.filled_qty() + child_remaining;
    let market = session.build_market_view();
    let score = (1..=10_000)
        .find(|score| {
            session
                .collect_plan_lifecycle_actions(
                    account,
                    &reversal_assessment(*score),
                    &market,
                    &session.state.plans,
                )
                .into_iter()
                .any(|action| matches!(
                    action,
                    PlanLifecycleAction::Restructure {
                        child_order_id: Some(id),
                        revision: PlanRevision { target: PlanTarget::ShareCount(target), .. },
                        ..
                    } if id == child_id && target < exposure
                ))
        })
        .expect("fixture must offer a smaller target than the old child's exposure");
    let mut roots = PlanChainOperationBatch::empty();
    roots.push_lifecycle(account, reversal_assessment(score), market.clone());
    roots.push_account_execution(account, market);
    let mut observation =
        crate::session::plan_chain_candidates::FrozenPlanChainObservation::capture(&session)
            .unwrap();
    let ready = PlanContinuationDomain::scoped(&mut session, |domain| {
        roots.yield_adaptive_candidates(domain, &mut observation)
    })
    .unwrap();
    assert_eq!(ready.len(), 1);
    assert!(matches!(ready[0].intent, Intent::Cancel { id, .. } if id == child_id));

    // The stock book fills the entire old child before the cancellation reaches it.
    let plan_id = session
        .state
        .plans
        .active_investor_plan(account, &code)
        .unwrap()
        .plan_id();
    session
        .state
        .plans
        .apply(
            plan_id,
            PlanEvent::ChildOrderFilled {
                order_id: child_id,
                qty: child_remaining,
                child_complete: true,
                trading_day: u64::from(session.state.day),
            },
        )
        .unwrap();
    session
        .state
        .markets
        .get_mut(&code)
        .unwrap()
        .cancel(child_id)
        .unwrap();
    assert_eq!(
        session.state.plans.plan(plan_id).unwrap().status(),
        PlanStatus::Active
    );

    PlanContinuationDomain::scoped(&mut session, |domain| {
        roots.resume_adaptive_candidates(
            domain,
            [(
                account,
                code,
                ready[0].chain_generation_index,
                PlanRouteOutcome::Rejected(RejectionReason::OrderAlreadyFilled),
            )],
        )
    })
    .unwrap();
    assert!(PlanContinuationDomain::scoped(&mut session, |domain| roots
        .yield_adaptive_candidates(domain, &mut observation))
    .unwrap()
    .is_empty());
    let reports = roots.finish_adaptive().unwrap();
    assert!(reports.iter().any(|report| matches!(
        report.disposition,
        PlanExecutionDisposition::RouteRejected {
            reason: RejectionReason::OrderAlreadyFilled
        }
    )));
    assert_eq!(
        session.state.plans.plan(plan_id).unwrap().status(),
        PlanStatus::Terminated {
            reason: TerminationReason::Cancelled
        }
    );
    assert!(session
        .state
        .plans
        .plan(plan_id)
        .unwrap()
        .execution()
        .is_none());
}

fn drive_once(
    session: &mut GameSession,
    assessments: &BTreeMap<StockId, CandidateAssessment>,
) -> Vec<Event> {
    // D3b 件 4 fixture 适配（runtime 分支）：复审候选经注入通道下行组内
    //（chain_restructure 测试的 drive_once 等价面——旧管线执行链
    //（commit_injected_plan_roots）在 runtime 下无旧市场簿子单，撤单
    // 路由必须由组线程承载）；事件 id 域统一映射回合簿合成域
    //（stock<<48|serial——测试断言沿用合成 id；事件桥批 8e 近似映射
    // 登记的差异在驱动边界收敛）。
    if session.runtime_driver.is_some() {
        session.inject_review_assessments_via_runtime(AccountId(1), assessments.clone());
        session.force_due_via_runtime(&[AccountId(1)], session.state.tick + 1);
        let events = session.step().expect("healthy step");
        return map_event_order_ids_to_synthetic(events);
    }
    observe_account_risk_for_review(session, AccountId(1));
    let mut plans = std::mem::take(&mut session.state.plans);
    let view = session.build_market_view();
    let mut operations = PlanChainOperationBatch::empty();
    let observation: &GameSession = session;
    let before = plans.clone();
    let actions =
        observation.collect_plan_lifecycle_actions(AccountId(1), assessments, &view, &plans);
    assert_eq!(
        plans, before,
        "deciding plan actions must not write the plan book"
    );
    super::apply_plan_lifecycle_actions(actions, session, &view, &mut plans, &mut operations);
    session.state.plans = plans;
    crate::session::pipeline::commit_injected_plan_roots_for_test(session, operations)
}

/// runtime 事件 id 域映射（serial→合成：OrderCanceled/OrderAccepted
/// 的 id 配 code 高位——chain_restructure 断言沿用旧管线合成域）。
fn map_event_order_ids_to_synthetic(events: Vec<Event>) -> Vec<Event> {
    events
        .into_iter()
        .map(|event| match event {
            Event::OrderCanceled {
                seq,
                account,
                code,
                id,
                remaining_qty,
            } => Event::OrderCanceled {
                seq,
                account,
                code,
                id: OrderId(crate::runtime::group::desk_order_id(
                    code.0 as crate::runtime::StockIdx,
                    crate::runtime::group::desk_order_serial(id.0),
                )),
                remaining_qty,
            },
            Event::OrderAccepted {
                seq,
                account,
                code,
                id,
                side,
                price,
                remaining_qty,
            } => Event::OrderAccepted {
                seq,
                account,
                code,
                id: OrderId(crate::runtime::group::desk_order_id(
                    code.0 as crate::runtime::StockIdx,
                    crate::runtime::group::desk_order_serial(id.0),
                )),
                side,
                price,
                remaining_qty,
            },
            other => other,
        })
        .collect()
}

fn observe_account_risk_for_review(session: &mut GameSession, account: AccountId) {
    let equity = session.account_equity(account).unwrap();
    let observed = crate::experience::ExperienceMoment {
        civil_date: session.civil_date(),
        market_minute: session.current_market_minute(),
        trading_day: u64::from(session.state.day),
    };
    crate::session::institutional_behavior::observe_institution_account_risk(
        session
            .state
            .belief_participants
            .get_mut(&account)
            .map(|participant| participant.belief_mut())
            .unwrap(),
        equity,
        observed,
    )
    .unwrap();
}

fn plan_summary(session: &GameSession) -> (Side, u64, u64, String) {
    session
        .investor_plans_debug()
        .into_iter()
        .find(|(account, ..)| account == &AccountId(1))
        .map(|(_, _, direction, target, filled, status)| (direction, target, filled, status))
        .expect("institution plan must exist")
}

#[test]
fn mid_day_reversal_cancels_the_in_flight_child_before_flipping() {
    let mut session = seeded_buy_plan_with_child();
    let child_id = session
        .state
        .plans
        .active_investor_plan(AccountId(1), &session.stock_id("000812").unwrap())
        .and_then(|plan| plan.active_child_order_id())
        .expect("child must be in flight");

    // 反向信号跨过 ±2000bp 迟滞：Buy → Sell。
    let events = drive_once(&mut session, &reversal_assessment(-6_000));

    assert!(
        events.iter().any(|event| matches!(
            event,
            Event::OrderCanceled { id, .. } if *id == child_id
        )),
        "the in-flight child must be really canceled BEFORE the reversal: {events:?}"
    );
    let (direction, _target, filled, status) = plan_summary(&session);
    assert_eq!(direction, Side::Sell, "plan must have flipped to Sell");
    assert_eq!(filled, 0, "ReverseRestart resets the fill progress");
    assert_eq!(status, "Active");
    // 撤单清空了计划执行腿的在途子单引用——反向后的新子单不会被
    // 「第二在途子单」守卫卡死（install_execution 可覆盖安装）。
    assert!(
        session
            .state
            .plans
            .active_investor_plan(AccountId(1), &session.stock_id("000812").unwrap())
            .is_none_or(|plan| plan.active_child_order_id().is_none()),
        "the reversed plan must no longer carry the canceled child"
    );
}

#[test]
fn mid_day_termination_cancels_the_in_flight_child_first() {
    let mut session = seeded_buy_plan_with_child();
    let child_id = session
        .state
        .plans
        .active_investor_plan(AccountId(1), &session.stock_id("000812").unwrap())
        .and_then(|plan| plan.active_child_order_id())
        .expect("child must be in flight");
    // 已成交 50 万股。弱正信号下仍有买入需求，不能因其小于历史成交而终止。
    // 随后撤回买入意见，才应先撤真实子单再终止计划。
    // D3b 件 4 fixture 适配：runtime 下镜像簿写入组权威不感知——同一
    // 变换经簿通道直施组簿。
    {
        let code = session.stock_id("000812").unwrap();
        // 把真实在途子单的剩余量临时视为 500_100，推进 500_000 后仍余 100 在途。
        let advance = move |plans: &mut crate::plans::PlanBook| {
            plans
                .restore_child_remaining_qty(
                    crate::plans::PlanId {
                        owner: AccountId(1),
                        sequence: 0,
                    },
                    Some(500_100),
                )
                .unwrap();
            plans
                .record_child_fill(AccountId(1), &code, crate::Side::Buy, child_id, 500_000, 0)
                .unwrap();
        };
        if session.runtime_driver.is_some() {
            session.mutate_plan_book_via_runtime(AccountId(1), Box::new(advance));
        } else {
            advance(&mut session.state.plans);
        }
    }

    let kept = drive_once(&mut session, &reversal_assessment(1_000));
    assert!(!kept.iter().any(|event| matches!(
        event, Event::OrderCanceled { id, .. } if *id == child_id
    )));
    let (direction, target, filled, status) = plan_summary(&session);
    assert_eq!((direction, filled), (Side::Buy, 500_000));
    assert!(target > filled && target - filled < filled);
    assert_eq!(status, "Active");

    let events = drive_once(&mut session, &reversal_assessment(0));

    assert!(
        events.iter().any(|event| matches!(
            event,
            Event::OrderCanceled { id, .. } if *id == child_id
        )),
        "termination must really cancel the in-flight child first: {events:?}"
    );
    let (_, _, _, status) = plan_summary(&session);
    assert_eq!(
        status, "Terminated { reason: Cancelled }",
        "买入意见撤回后应终止计划"
    );
    // 终止路径连链接母单条目一并移除（计划已死，不再有后续子单）。
    assert!(
        session
            .state
            .plans
            .active_investor_plan(AccountId(1), &session.stock_id("000812").unwrap())
            .is_none(),
        "the dead plan must leave the active index"
    );
}

#[test]
fn mid_day_termination_removes_a_linked_parent_without_an_active_child() {
    // Given: a plan-linked parent whose child has already resolved but whose plan remains active.
    let mut session = seeded_buy_plan_with_child();
    let code = session.stock_id("000812").unwrap();
    // 子单已解决而计划仍活跃：直接把执行腿重装为无在途子单。
    // D3b 件 4 适配：runtime 下同一变换经组簿通道（镜像写入组权威
    // 不感知）。
    {
        let relink = move |plans: &mut crate::plans::PlanBook| {
            plans
                .restore_child_remaining_qty(
                    PlanId {
                        owner: AccountId(1),
                        sequence: 0,
                    },
                    Some(500_100),
                )
                .unwrap();
            let real_child = plans
                .plan(PlanId {
                    owner: AccountId(1),
                    sequence: 0,
                })
                .unwrap()
                .active_child_order_id()
                .unwrap();
            plans
                .record_child_fill(
                    AccountId(1),
                    &code,
                    crate::Side::Buy,
                    real_child,
                    500_000,
                    0,
                )
                .unwrap();
            plans
                .record_child_released(AccountId(1), &code, real_child, 0, false)
                .unwrap();
        };
        if session.runtime_driver.is_some() {
            session.mutate_plan_book_via_runtime(AccountId(1), Box::new(relink));
        } else {
            relink(&mut session.state.plans);
        }
    }

    // 无在途子单时撤回买入意见，也必须清除已链接的执行腿。
    let events = drive_once(&mut session, &reversal_assessment(0));

    // Then: no child cancellation is needed, but the dead plan cannot retain the parent slot.
    assert!(!events
        .iter()
        .any(|event| matches!(event, Event::OrderCanceled { .. })));
    assert_eq!(plan_summary(&session).3, "Terminated { reason: Cancelled }");
    assert!(
        session
            .state
            .plans
            .plan(PlanId {
                owner: AccountId(1),
                sequence: 0
            })
            .unwrap()
            .execution()
            .is_none(),
        "a terminated plan must not retain an execution leg"
    );
}

#[test]
fn mid_day_restructure_in_a_non_cancellable_phase_keeps_plan_and_child() {
    // D3b 件 4 适配登记：相位=世界 tick 权威（fixture 直改 session tick
    // 即锁步漂移）；非连续段的复审 Observe 语义（child_cancellable_
    // now=false → 不撤不终止）由共享决策核+phase_is_continuous 同式
    // 判定承载，runtime 分支跳过本相位伪造用例。
    if crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = seeded_buy_plan_with_child();
    let child_id = session
        .state
        .plans
        .active_investor_plan(AccountId(1), &session.stock_id("000812").unwrap())
        .and_then(|plan| plan.active_child_order_id())
        .expect("child must be in flight");
    // ticks_per_day=100、closing_auction_ticks=10 ⇒ tick ≥ 90 为收盘集合
    // 竞价（不可撤阶段）。
    session.state.tick = 95;
    session.fixture_sync_market_modes_for_test();
    crate::session::pipeline::staged_decision::stage(
        crate::session::pipeline::NpcDecisionHandover::new(
            session.state.tick,
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ),
    );

    let events = drive_once(&mut session, &reversal_assessment(-6_000));

    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::OrderCanceled { .. })),
        "non-cancellable phase must not route a cancel: {events:?}"
    );
    let (direction, _target, filled, status) = plan_summary(&session);
    assert_eq!(direction, Side::Buy, "the plan must stay untouched (Keep)");
    assert_eq!(filled, 0);
    assert_eq!(status, "Active");
    // 旧子单保持自身生命周期（仍在簿上），冲突新单由执行适配器的
    // IncompatibleExecutionState 守卫抑制——绝不搁置孤儿。
    assert!(
        session
            .state
            .markets
            .get(&session.stock_id("000812").unwrap())
            .map(|market| market.resting_order_count() > 0)
            .unwrap_or(false),
        "the resting child must stay in the book"
    );
    assert_eq!(
        session
            .state
            .plans
            .active_investor_plan(AccountId(1), &session.stock_id("000812").unwrap())
            .and_then(|plan| plan.active_child_order_id()),
        Some(child_id),
        "the plan execution leg must still reference its child"
    );
}

fn probe_session() -> GameSession {
    probe_session_with_size(1_000)
}

fn probe_session_with_size(order_size: u32) -> GameSession {
    let setup = SessionSetup {
        company_system: None,
        dividend_tax_mode: None,
        flat_withholding_bp: None,
        rights_offering_enabled: false,
        issuer_repurchase_enabled: false,
        par_value_per_share: None,
        auto_corporate_foundation: false,
        report_frequency: None,
        company_operations: None,
        groups: Vec::new(),
        stocks: vec![StockSpec {
            code: StockCode("000812".to_string()),
            exchange: StockExchange::Shenzhen,
            initial_price: Money::from_cents(285),
            category: SecurityCategory::StMainBoard,
            limit_pct: 0.10,
            tick: Money::from_cents(1),
            total_shares: 1_000_000,
            float_shares: 400_000,
        }],
        npcs: NpcSetup {
            retail_count: 0,
            inst_count: 1,
            hot_count: 0,
            retail_cash_median: Money::from_cents(60_000),
        },
        config: crate::config::GameConfig::proposed_defaults(),
        strategy_params: crate::strategy::StrategyParams {
            retail: crate::strategy::RetailParams {
                arrival_rate: 0.0,
                order_size_mean: 100,
                chase_prob: 0.0,
            },
            inst: crate::strategy::InstParams {
                margin: 0.05,
                order_size,
            },
            hot: crate::strategy::HotParams {
                lookback: 3,
                trend_threshold: 0.02,
                order_size: 100,
            },
        },
        ticks_per_day: 100,
        auction_ticks: 0,
        closing_auction_ticks: 10,
        history_len: 5,
        t1_enabled: true,
        float_allocation: FloatAllocation::random(),
        start_date: crate::CivilDate::from_iso("2030-01-07").unwrap(),
        simulation_policy_id: SIMULATION_POLICY_ID.to_string(),
        etf_market: None,
        stabilization_fund: None,
        runtime_sync_policy: Default::default(),
    };
    GameSession::new(setup, 42).unwrap()
}

/// Runs the plan-chain allocation, quote, and router path for a sell plan.  It uses a
/// call-auction window to give the quote policy a protected two-sided empty-book quote,
/// so the assertion observes a real routed child rather than a policy wait.
fn route_sell_plan(holding_qty: u32, target_qty: u32, order_size: u32) -> Vec<Event> {
    let mut session = probe_session_with_size(order_size);
    let owner = AccountId(1);
    let code = session.stock_id("000812").unwrap();
    session.state.setup.auction_ticks = 10;
    session.fixture_sync_market_modes_for_test();
    session
        .fixture_account_mut(&owner)
        .unwrap()
        .fixture_insert_position(
            code,
            crate::Position::from_restored_parts(
                u64::from(holding_qty),
                0,
                i64::from(holding_qty) * 285,
                0,
            ),
        );
    session
        .state
        .plans
        .create(PlanOpen {
            account: owner,
            code,
            direction: Side::Sell,
            target: PlanTarget::ShareCount(u64::from(target_qty)),
            opinion: PlanOpinion {
                signal_score_bp: -8_000,
                source: OpinionSource::Blended,
            },
            confidence_bp: 8_000,
            urgency: Urgency::Normal,
            horizon_trading_days: 5,
            created_trading_day: u64::from(session.state.day),
        })
        .unwrap();
    let plans = std::mem::take(&mut session.state.plans);
    let view = session.build_market_view();
    let mut operations = PlanChainOperationBatch::empty();

    let observation: &GameSession = &session;
    if let Some(cursor) = observation.prepare_plan_quotes_for_account(owner, &view, &plans) {
        operations.push_quote_plans(cursor);
    }
    session.state.plans = plans;
    crate::session::pipeline::commit_injected_plan_roots_for_test(&mut session, operations)
}

fn force_attention(session: &mut GameSession, id: AccountId) {
    let attention = session.state.npc_attention.get_mut(&id).unwrap();
    attention.base_probability = 1.0;
    attention.next_attention_candidate_tick = 0;
    session.state.attention_scheduler.enqueue(0, id);
}

#[test]
fn restructure_rejection_preserves_old_plan_parent_order_and_reservation() {
    // D5 pin+登记（注入通道旧管线专有）：restructure 注入经
    // commit_injected_plan_roots（旧管线 tick 事务——plan_tick/
    // apply_tick_shadow 直调，runtime 形态 session 的旧簿恒空使
    // ledger/book 对拍崩）；组内拒收回执消费面未迁移（D3b 件 4
    // 同族登记）。等价锚：组内定向撤单路由的不存在单拒收（d3b3
    // serial 逆解实测）+拒收回执域 D5 收口后补。
    if crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = seeded_buy_plan_with_child();
    let code = session.stock_id("000812").unwrap();
    let owner = AccountId(1);
    let old = session
        .state
        .plans
        .active_investor_plan(owner, &code)
        .unwrap()
        .clone();
    let plans_snapshot = serde_json::to_value(&session.state.plans).unwrap();
    let reservation = session.reserved_cash_for_account(owner).unwrap();
    let order_count = session.state.markets[&code].resting_order_count();
    let mut batch = PlanChainOperationBatch::empty();
    batch.push_restructure(
        owner,
        old.plan_id(),
        code,
        Some(OrderId(999_999)),
        false,
        PlanRevision {
            reason: RevisionReason::SignalShift,
            trading_day: u64::from(session.state.day),
            direction: Side::Sell,
            target: PlanTarget::ShareCount(100),
            opinion: PlanOpinion {
                signal_score_bp: -6_000,
                source: OpinionSource::Blended,
            },
            confidence_bp: 8_000,
            urgency: Urgency::Normal,
            below_filled_rationale: None,
        },
    );
    let events =
        crate::session::pipeline::commit_injected_plan_roots_for_test(&mut session, batch);

    let current = session.state.plans.plan(old.plan_id()).unwrap();
    assert_eq!(current.direction(), old.direction());
    assert_eq!(current.target(), old.target());
    assert_eq!(current.filled_qty(), old.filled_qty());
    assert_eq!(current.active_child_order_id(), old.active_child_order_id());
    assert_eq!(
        serde_json::to_value(&session.state.plans).unwrap(),
        plans_snapshot
    );
    assert_eq!(
        session.reserved_cash_for_account(owner).unwrap(),
        reservation
    );
    assert_eq!(
        session.state.markets[&code].resting_order_count(),
        order_count
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event,
                Event::IntentRejected {
                    reason: RejectionReason::OrderNotFound,
                    ..
                }
            ))
            .count(),
        1
    );
}

#[test]
fn active_trader_intraday_plan_opens_normal_instead_of_urgent_limit_sweep() {
    let code = StockId(0);
    let profile = crate::strategy::StrategyProfile::Institution(
        crate::strategy::InstitutionStyle::ActiveTrader,
    );
    let weights = crate::strategy::default_analysis_weights(&profile);
    let analysis = crate::strategy::AnalysisProfile::new(weights, None).unwrap();
    let mut rng = crate::session::SplitMix64::new(7);
    let belief = BeliefBook::new(AccountId(10), profile, analysis, &mut rng);
    let chain_params = crate::strategy::BeliefChainParams {
        margin: 0.02,
        order_size: 50_000,
        position_step_bp: 1_000,
        daily_plan_review: true,
    };
    let open = open_position_action(
        OpenPositionAssessment {
            account: AccountId(10),
            code: &code,
            price: Money::from_cents(1000),
            held_qty: 0,
            equity: Money::from_cents(100_000_000),
            score: Some(crate::plans::SignalScore::new(5_000).unwrap()),
            fundamental_ready: true,
        },
        OpenPositionPolicy {
            belief: &belief,
            reverse_revision_threshold_bp: 2_000,
            chain_params: &chain_params,
            style: Some(crate::strategy::InstitutionStyle::ActiveTrader),
            phase_continuous: true,
            trading_day: 0,
            lot: 100,
            max_holdable_shares: 1_000_000,
        },
        |_side, _conf, _horizon| Urgency::Urgent,
    )
    .expect("active trader opens intraday plan");

    assert_eq!(
        open.urgency,
        Urgency::Normal,
        "ActiveTrader 日内计划开仓应为 Normal 逐档报价，避免无估值直接挂涨跌停扫穿盘口"
    );
}

#[test]
fn continuous_one_sided_empty_book_still_quotes_resting_liquidity() {
    let code = StockId(0);
    let config = GameConfig::proposed_defaults();
    let mut buy_book = PlanBook::default();
    let buy_id = buy_book
        .create(PlanOpen {
            account: AccountId(12),
            code,
            direction: Side::Buy,
            target: PlanTarget::ShareCount(20_000),
            opinion: PlanOpinion {
                signal_score_bp: 4_000,
                source: OpinionSource::Blended,
            },
            confidence_bp: 7_000,
            urgency: Urgency::Patient,
            horizon_trading_days: 10,
            created_trading_day: 0,
        })
        .unwrap();
    let buy_plan = buy_book.plan(buy_id).unwrap();

    // 买盘全空但卖一仍在：耐心买方机构应挂出承接买单，而不是返回 IncompleteBook 罢工。
    let decision = decide_plan_quote(PlanQuoteInputs {
        account: AccountId(12),
        plan: buy_plan,
        price: Money::from_cents(1000),
        best_bid: None,
        best_ask: Some(Money::from_cents(1002)),
        phase: TradingPhase::Continuous,
        band_up: Money::from_cents(1100),
        band_down: Money::from_cents(900),
        legal_bound: Money::from_cents(1100),
        apply_price_cage: false,
        per_share: Some(&PerShareRange {
            pessimistic: Money::from_cents(950),
            optimistic: Money::from_cents(1080),
        }),
        urgency: Urgency::Patient,
        deadline_only: false,
        pause: PauseAssessment::Clear,
        remaining: 20_000,
        order_size: 20_000,
        lot: 100,
        max_order_qty: 1_000_000,
        sellable: 0,
        active_child: None,
        cancellable_now: true,
        tick_size: Money::from_cents(1),
        allocation_cash: Money::from_cents(100_000_000),
        config: &config,
    })
    .expect("buy plan produces quote");

    assert!(
        matches!(
            decision.action,
            crate::plans::QuoteAction::Submit { price, qty }
                if price >= Money::from_cents(900) && price <= Money::from_cents(1001) && qty > 0
        ),
        "买盘单边为空时耐心买方机构应挂出承接买单，实际={decision:?}"
    );
}

#[test]
fn institutional_zero_position_observation_permits_a_fresh_buy() {
    let mut session = probe_session();
    let account = AccountId(1);
    let code = StockId(0);
    let price = session.state.markets[&code].last_price();
    let moment = crate::experience::ExperienceMoment {
        civil_date: session.civil_date(),
        market_minute: session.current_market_minute(),
        trading_day: u64::from(session.state.day),
    };
    let memory = session
        .state
        .belief_participants
        .get_mut(&account)
        .unwrap()
        .belief_mut()
        .experience_mut();
    memory.clear_stale_institutional_holding(&code);
    memory
        .record_institutional_fill_dated(
            &code,
            Side::Buy,
            price,
            0,
            100,
            Money::from_cents(5),
            false,
            1,
            moment,
        )
        .unwrap();
    memory
        .record_institutional_fill_dated(
            &code,
            Side::Sell,
            price,
            100,
            0,
            Money::from_cents(7),
            false,
            2,
            moment,
        )
        .unwrap();
    session
        .fixture_account_mut(&account)
        .unwrap()
        .fixture_insert_position(code, crate::Position::from_restored_parts(0, 0, 0, 0));
    observe_account_root_for_latch(&mut session, account);
    let memory = session
        .state
        .belief_participants
        .get_mut(&account)
        .unwrap()
        .belief_mut()
        .experience_mut();
    assert!(!memory.feedback.stocks.contains_key(&code));
    memory
        .record_institutional_fill_dated(
            &code,
            Side::Buy,
            price,
            0,
            100,
            Money::from_cents(4),
            false,
            3,
            moment,
        )
        .unwrap();
    assert_eq!(
        memory.feedback.stocks[&code].institutional_fees_paid,
        Some(Money::from_cents(4))
    );
    assert_eq!(memory.feedback.exit_records.len(), 1);
}
include!("review_remaining_tests.rs");
