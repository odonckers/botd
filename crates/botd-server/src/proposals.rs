//! Only a local owner can authorize processing and separately release output.
use crate::connection::{Context, error};
use crate::devices::Refusal;
use botd_protocol::{
    CallId, ErrorCode, RequestBody, ResponseBody, ResponseFrame, ServerFrame, TaskProposal,
};
use std::time::Duration;
use tokio::sync::Semaphore;

type Answer = std::pin::Pin<Box<dyn Future<Output = Option<String>> + Send>>;
pub(crate) struct Worker {
    model: String,
    call: Box<dyn Fn(String) -> Answer + Send + Sync>,
    limit: Semaphore,
}

impl crate::Server {
    /// Install an explicit stateless text worker with no authority to run tools.
    pub fn proposal_worker(
        &mut self,
        model: String,
        call: impl Fn(String) -> Answer + Send + Sync + 'static,
    ) {
        self.context.proposals = Some(Worker {
            model,
            call: Box::new(call),
            limit: Semaphore::new(4),
        });
    }
}

fn denied() -> Refusal {
    (ErrorCode::Forbidden, "proposal unavailable".into())
}

pub(crate) async fn review(context: &Context, id: CallId, body: RequestBody) -> ServerFrame {
    let result = match body {
        RequestBody::RunProposal { reviewed, model } => run(context, &reviewed, &model).await,
        RequestBody::ReleaseProposal { reviewed }
            if context.engine.guest_scope(&[reviewed.bot]) =>
        {
            context.devices.release_text(&reviewed)
        }
        _ => Err(denied()),
    };
    match result {
        Ok(slot) => ServerFrame::Response(ResponseFrame {
            id,
            body: ResponseBody::Proposal {
                proposal: Box::new(slot),
            },
        }),
        Err((code, msg)) => error(id, code, msg),
    }
}

async fn run(
    context: &Context,
    reviewed: &TaskProposal,
    model: &str,
) -> Result<TaskProposal, Refusal> {
    let worker = context.proposals.as_ref().ok_or_else(denied)?;
    if worker.model != model || !context.engine.guest_scope(&[reviewed.bot]) {
        return Err(denied());
    }
    let _permit = worker
        .limit
        .try_acquire()
        .map_err(|_| (ErrorCode::Unavailable, "proposal worker busy".into()))?;
    let claimed = context.devices.claim_text(reviewed, model)?;
    let active =
        || context.engine.guest_scope(&[claimed.bot]) && context.devices.text_active(&claimed);
    if !active() {
        return Err(denied());
    }
    let prompt = claimed.prompt.clone().ok_or_else(denied)?;
    tracing::info!(command=%claimed.command,bot=%claimed.bot,"proposal run claimed");
    let call = tokio::time::timeout(Duration::from_secs(60), (worker.call)(prompt));
    tokio::pin!(call);
    let mut recheck = tokio::time::interval(Duration::from_millis(100));
    let answer = loop {
        tokio::select! {
            biased;
            _ = recheck.tick() => if !active() {return Err(denied());},
            result = &mut call => break result.ok().flatten(),
        }
    };
    if !active() {
        return Err(denied());
    }
    context.devices.finish_text(&claimed, answer)
}
