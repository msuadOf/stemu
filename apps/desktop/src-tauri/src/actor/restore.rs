//! 读档校验、归档租约与时间线换代。只有替换已提交后才生成新的 IPC 基线。
use super::{
    failure, require_generation, BaselineError, HostEventSink, HostFailure, RestoreResult,
    SessionActor,
};
use engine::{session::protocol::ProtocolSession, SaveSlot, SessionError};
use libos::native_async;
use native_store::StoreError;
use std::sync::Arc;

impl<S: HostEventSink> SessionActor<S> {
    pub(super) async fn restore(
        &mut self,
        generation: u64,
        slot: Box<SaveSlot>,
    ) -> Result<RestoreResult, BaselineError> {
        require_generation(generation, self.generation)?;
        let restored = ProtocolSession::restore_owned(*slot)?;
        let settings = engine::session::replacement::RestoreSettings::capture(
            &self.pacing,
            self.pause_preferences,
        );
        let replacement_plan =
            engine::session::replacement::ReplacementPlan::prepare(self.generation)?;
        let next_generation = replacement_plan.generation();
        let ingress = self.ingress.clone();
        let new_ingress = restored.shared_ingress();
        let install_ingress = move || -> Result<(), StoreError> {
            let mut ingress = ingress.write().map_err(|_| {
                // 1314：ingress 生命周期锁中毒。
                SessionError::ResourceLimit(engine::error::ValidationFault::bare(1314))
            })?;
            replacement_plan.install_ingress(&mut ingress, new_ingress)?;
            Ok(())
        };
        let next_epoch = self
            .archive_epoch
            .checked_add(1)
            .ok_or_else(|| StoreError::Invalid("桌面归档 writer epoch 已耗尽".into()))?;
        if let Some((writer, _)) = self.archive.as_ref() {
            let writer = writer.clone();
            let lane = self
                .archive_lane
                .as_ref()
                .ok_or_else(|| StoreError::Invalid("桌面归档任务未初始化".into()))?;
            let renewed = lane
                .execute(move || writer.renew_after(None, install_ingress))
                .await?;
            if let Some((writer, _)) = self.archive.as_mut() {
                *writer = renewed;
            }
        } else {
            install_ingress()?;
        }
        self.archive_epoch = next_epoch;
        self.archive_order.install(next_generation, next_epoch);
        let retired = replacement_plan
            .commit(&mut self.game, &mut self.generation, restored)
            .expect("串行 authority 的已围栏计划不能过期");
        libos::deferred_drop::defer(retired);
        self.game.prepare_public_baseline();
        let next_timeline = uuid::Uuid::new_v4().to_string();
        self.timeline_id = Arc::from(next_timeline.as_str());
        self.delivery
            .replace(self.session_id.to_string(), next_timeline, next_generation);
        settings.install(&mut self.pacing, self.game.tick(), native_async::now());
        self.pause_preferences = settings.pause;
        self.baseline_candidate("restore", "desktop.actor.restore")
            .map_err(|error| {
                let mut failure = match error {
                    BaselineError::Catalog(source) => {
                        HostFailure::catalog(&source, "restore", "desktop.actor.restore")
                    }
                    other => HostFailure::archive(&other.to_string()),
                }
                .at_session(&self.game);
                failure.context.generation = Some(self.generation.to_string());
                failure.recoverable = false;
                BaselineError::Committed {
                    failure: Box::new(failure),
                    replacement: replacement_plan.receipt(),
                    timeline_id: self.timeline_id.to_string(),
                }
            })
    }

    pub(super) fn baseline_candidate(
        &mut self,
        operation: &'static str,
        location: &'static str,
    ) -> Result<RestoreResult, BaselineError> {
        #[cfg(feature = "host-parity")]
        if operation == "restore" && std::mem::take(&mut self.contract_catalog_failure) {
            return self.finish_catalog_baseline(
                Err(
                    engine::session::CompanyCatalogViewError::UnknownListedStock {
                        company: engine::company::CompanyId(7),
                    },
                ),
                operation,
                location,
            );
        }
        let catalog = self.game.company_catalog_view();
        self.finish_catalog_baseline(catalog, operation, location)
    }

    pub(super) fn finish_catalog_baseline(
        &mut self,
        catalog: Result<
            Vec<engine::session::CompanyCatalogEntry>,
            engine::session::CompanyCatalogViewError,
        >,
        operation: &'static str,
        location: &'static str,
    ) -> Result<RestoreResult, BaselineError> {
        let captured = match engine::session::baseline::CapturedBaseline::with_catalog(
            &self.game,
            Some(engine::AccountId(0)),
            self.pacing.latest_failure().cloned(),
            catalog,
        ) {
            Ok(captured) => captured,
            Err(error) => {
                self.stop_after_host_failure(failure::HostFailure::catalog(
                    &error, operation, location,
                ));
                return Err(BaselineError::Catalog(error));
            }
        };
        if captured.discovered_failure {
            if let Some(failure) = captured.failure.clone() {
                self.stop_after_host_failure(failure);
            }
        }
        let publication_ordinal = self.delivery.offer_baseline_fence().to_string();
        Ok(RestoreResult {
            snapshot: captured.snapshot,
            working_orders: captured.working_orders,
            intraday: captured.intraday,
            publication_ordinal,
            observer_lease: self.delivery.observer_lease().to_string(),
            latest_checkpoint: captured.latest_checkpoint,
            stock_catalog: captured.stock_catalog,
            company_catalog: captured.company_catalog,
            civil_date: captured.civil_date,
            timeline_id: self.timeline_id.to_string(),
            generation: self.generation.to_string(),
            failure: self.pacing.latest_failure().cloned(),
        })
    }
}
