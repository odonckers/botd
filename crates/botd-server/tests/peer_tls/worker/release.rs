use super::*;
use botd_server::links::decisions::{ResultOffer, WorkerStart};

const SUMMARY: &str = "Both checks passed. No files exported.";

impl Trial {
    async fn returning(&mut self) -> Result<WorkerStart, PeerError> {
        let owner = self.engine.identity().local_origin();
        let review = self
            .pair
            .receive(&self.work)
            .await
            .returning_worker_review(
                &self.engine,
                self.pair.links.clone(),
                self.pair.policy.clone(),
            )
            .await?;
        let offer = self
            .journal
            .offer_worker(&self.engine, &owner, self.decision, review)
            .await?;
        let id = offer.id();
        self.journal.reserve_worker(&owner, offer, id)
    }

    async fn summary(&mut self) -> ResultOffer {
        let start = self.returning().await.unwrap();
        start
            .run_for_return(
                &self.engine,
                &self.engine.identity().local_origin(),
                async |job| {
                    assert_eq!(job.request()?.task_id(), self.task);
                    Ok(SUMMARY.to_owned())
                },
            )
            .await
            .unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn confirmed_summary_keeps_the_original_parent_and_cannot_be_replayed() {
    let mut t = Trial::setup(true, true, true).await;
    let owner = t.engine.identity().local_origin();
    let offer = t.summary().await;
    let preview = offer.preview(&owner).unwrap();
    let start = t.journal.reservation(t.task).unwrap().unwrap();
    assert_eq!(preview.start, start);
    assert_eq!(preview.text, SUMMARY);
    let id = preview.release;
    assert_ne!(id, start);
    assert_ne!(id, t.decision);
    assert_eq!(t.journal.release_reservation(t.task).unwrap(), None);
    let release = t.journal.reserve_release(&owner, offer, id).unwrap();
    let mut calls = 0;
    release
        .deliver(&t.engine, &owner, |summary| {
            calls += 1;
            assert_eq!(
                summary.binding.sender_key,
                t.pair.mac.authority.key_fingerprint
            );
            assert_eq!(
                summary.binding.receiver_key,
                t.pair.nas.authority.key_fingerprint
            );
            assert_eq!(summary.binding.enrollment, t.pair.version.enrollment);
            assert_eq!(summary.delivery.issuer, t.pair.mac.authority.issuer);
            assert_eq!(summary.delivery.command, t.pair.attempt().command);
            assert_eq!(summary.parent, build_request().parent.unwrap());
            assert_eq!(summary.task, t.task);
            assert_eq!(summary.scope, &t.pair.outbound.link[0].scope);
            assert_eq!(summary.start, start);
            assert_eq!(summary.release, id);
            assert_eq!(summary.text, SUMMARY);
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(calls, 1);
    let bytes = std::fs::read_to_string(t.path.path().join("decisions.json")).unwrap();
    assert!(!bytes.contains(SUMMARY));
    t.engine.shutdown().await;
    drop(t.engine);
    drop(t.journal);
    t.engine = boot_receiver(t.root.path(), &t.db, &t.pair.nas.authority).await;
    t.journal = Decisions::open(t.path.path(), &t.pair.nas.authority).unwrap();
    assert_eq!(t.journal.release_reservation(t.task).unwrap(), Some(id));
    assert!(matches!(t.returning().await, Err(PeerError::Conflict)));
    assert_one_queued_task(&t.engine, &t.db, t.task).await;
    t.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_start_grant_does_not_allow_a_return() {
    let mut t = Trial::new(true, true).await;
    assert!(matches!(
        t.returning().await,
        Err(PeerError::Denied(Denial::LinkAccess))
    ));
    // A live policy alone cannot supply the missing registry grant.
    {
        let mut p = t.pair.policy.lock().unwrap();
        let mut g = p.link[0].clone();
        g.scope.action = Action::ReturnResult;
        p.bot.push(g.clone());
        p.link.push(g);
    }
    assert!(t.returning().await.is_err());
    let owner = t.engine.identity().local_origin();
    let offer = t.offer(&build_request()).await.unwrap();
    let id = offer.id();
    let start = t.journal.reserve_worker(&owner, offer, id).unwrap();
    assert!(
        start
            .run_for_return(&t.engine, &owner, async |_| panic!(
                "upgraded ordinary start"
            ))
            .await
            .is_err()
    );
    assert_eq!(t.journal.release_reservation(t.task).unwrap(), None);
    t.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn start_id_device_or_revoked_permission_cannot_confirm_a_return() {
    for case in ["start", "device", "revoked"] {
        let mut t = Trial::setup(true, true, true).await;
        let owner = t.engine.identity().local_origin();
        let phone = t
            .engine
            .identity()
            .device_origin(DeviceName::new("phone").unwrap());
        let offer = t.summary().await;
        assert!(offer.preview(&phone).is_err());
        let preview = offer.preview(&owner).unwrap();
        let id = if case == "start" {
            preview.start
        } else {
            preview.release
        };
        if case == "revoked" {
            t.pair.policy.lock().unwrap().bot.pop();
            assert!(matches!(
                offer.preview(&owner),
                Err(PeerError::Denied(Denial::BotAccess))
            ));
        }
        let by = if case == "device" { &phone } else { &owner };
        assert!(t.journal.reserve_release(by, offer, id).is_err());
        assert_eq!(t.journal.release_reservation(t.task).unwrap(), None);
        assert!(t.journal.reservation(t.task).unwrap().is_some());
        t.engine.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_spent_release_survives_withdrawal_journal_close_and_uncertain_delivery() {
    for case in ["withdraw", "reopen", "uncertain"] {
        let mut t = Trial::setup(true, true, true).await;
        let owner = t.engine.identity().local_origin();
        let offer = t.summary().await;
        let id = offer.preview(&owner).unwrap().release;
        let release = t.journal.reserve_release(&owner, offer, id).unwrap();
        if case == "withdraw" {
            t.pair.policy.lock().unwrap().link.pop();
        }
        if case == "reopen" {
            drop(t.journal);
            t.journal = Decisions::open(t.path.path(), &t.pair.nas.authority).unwrap();
        }
        let mut invoked = false;
        assert!(
            release
                .deliver(&t.engine, &owner, |_| {
                    invoked = true;
                    Err(PeerError::Unavailable)
                })
                .await
                .is_err()
        );
        assert_eq!(invoked, case == "uncertain");
        drop(t.journal);
        t.journal = Decisions::open(t.path.path(), &t.pair.nas.authority).unwrap();
        assert_eq!(t.journal.release_reservation(t.task).unwrap(), Some(id));
        assert!(t.returning().await.is_err());
        t.engine.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn malformed_summaries_and_failed_workers_never_offer_a_return() {
    for result in [
        Ok(String::from("  ")),
        Ok(String::from("message\x1b[2J")),
        Ok("é".repeat(8193)),
        Err(PeerError::Unavailable),
    ] {
        let mut t = Trial::setup(true, true, true).await;
        let owner = t.engine.identity().local_origin();
        let start = t.returning().await.unwrap();
        let offer = start
            .run_for_return(&t.engine, &owner, async move |_| result)
            .await;
        assert!(offer.is_err());
        assert_eq!(t.journal.release_reservation(t.task).unwrap(), None);
        assert!(t.journal.reservation(t.task).unwrap().is_some());
        t.engine.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn malformed_or_reused_release_records_cannot_reopen() {
    let mut t = Trial::setup(true, true, true).await;
    let owner = t.engine.identity().local_origin();
    let offer = t.summary().await;
    let id = offer.preview(&owner).unwrap().release;
    drop(t.journal.reserve_release(&owner, offer, id).unwrap());
    drop(t.journal);
    let path = t.path.path().join("decisions.json");
    let original: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for (key, value) in [
        ("id", original["entries"][0]["start"]["id"].clone()),
        ("id", serde_json::json!(t.decision)),
        ("at", serde_json::json!(0)),
        ("text", serde_json::json!(SUMMARY)),
    ] {
        let mut copy = original.clone();
        copy["entries"][0]["start"]["release"][key] = value;
        let bytes = serde_json::to_vec(&copy).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        assert!(Decisions::open(t.path.path(), &t.pair.nas.authority).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
    t.engine.shutdown().await;
}

#[path = "intake.rs"]
mod intake;
