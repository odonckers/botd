//! A bounded, operator-reviewed inbox. Nothing here enters the task engine.

use botd_domain::CommandId;

use super::{
    BTreeMap, BotId, ConnId, DeviceName, DeviceRole, Devices, ErrorCode, HashSet, Record, Refusal,
    State, TaskProposal, Timestamp, Uuid, internal, now_ms, stable,
};

const LIMIT: usize = 256;

fn refused() -> Refusal {
    (ErrorCode::Forbidden, "task proposal refused".into())
}

fn valid_prompt(text: &str) -> bool {
    text.len() <= 4096
        && !text.trim().is_empty()
        && text
            .chars()
            .all(|c| !c.is_control() || matches!(c, '\n' | '\t'))
}

fn independent(command: CommandId, bot: BotId, person: &str) -> bool {
    let Ok(id) = Uuid::parse_str(person) else {
        return false;
    };
    stable(id)
        && id.to_string() == person
        && stable(command.as_uuid())
        && stable(bot.as_uuid())
        && id != bot.as_uuid()
        && command.as_uuid() != id
        && command.as_uuid() != bot.as_uuid()
}

fn bound(slot: &TaskProposal, record: &Record) -> bool {
    slot.device == record.device
        && record.role == DeviceRole::Guest
        && record.paired_at <= slot.created_at
        && record.guest.as_ref().is_some_and(|g| {
            g.person == slot.person && g.expires_at == slot.expires_at && g.bots.contains(&slot.bot)
        })
}

pub(super) fn validate(
    slots: &[TaskProposal],
    records: &BTreeMap<DeviceName, Record>,
) -> Result<(), String> {
    if slots.len() > LIMIT {
        return Err("too many proposal slots".into());
    }
    let mut seen = HashSet::new();
    for slot in slots {
        let valid_submission = match (&slot.prompt, slot.submitted_at) {
            (Some(text), Some(at)) => {
                valid_prompt(text) && slot.created_at <= at && at < slot.expires_at
            }
            (None, None) => true,
            _ => false,
        };
        let valid_binding = match slot.revoked_at {
            Some(at) => at >= slot.submitted_at.unwrap_or(slot.created_at),
            None => records
                .get(&slot.device)
                .is_some_and(|record| bound(slot, record)),
        };
        if !seen.insert(slot.command)
            || slot.device.is_local()
            || !independent(slot.command, slot.bot, &slot.person)
            || slot.created_at.0 <= 0
            || slot.created_at >= slot.expires_at
            || !valid_submission
            || !valid_binding
        {
            return Err("invalid or duplicate task proposal".into());
        }
    }
    Ok(())
}

// Even a clock adjustment must never prevent a revocation.
fn revoke(slot: &mut TaskProposal, now: Timestamp) {
    slot.revoked_at = Some(now.max(slot.submitted_at.unwrap_or(slot.created_at)));
}

pub(super) fn revoke_device(slots: &mut [TaskProposal], device: &DeviceName) -> Vec<usize> {
    let now = Timestamp(now_ms());
    let mut changes = Vec::new();
    for (index, slot) in slots.iter_mut().enumerate() {
        if &slot.device == device && slot.revoked_at.is_none() {
            revoke(slot, now);
            changes.push(index);
        }
    }
    changes
}

impl State {
    pub(super) fn live_guest(&self, conn: ConnId, now: Timestamp) -> Option<&Record> {
        let mut devices = self
            .live
            .iter()
            .filter(|(_, live)| live.iter().any(|(id, _)| *id == conn));
        let (device, _) = devices.next()?;
        let record = self.records.get(device)?;
        (devices.next().is_none() && record.role == DeviceRole::Guest && record.active(now))
            .then_some(record)
    }

    fn slot(&self, command: CommandId) -> Result<usize, Refusal> {
        self.proposals
            .iter()
            .position(|p| p.command == command)
            .ok_or_else(refused)
    }
}

impl Devices {
    pub(crate) fn grant_proposal(
        &self,
        command: CommandId,
        device: DeviceName,
        person: String,
        bot: BotId,
    ) -> Result<TaskProposal, Refusal> {
        let mut state = self.state.lock().map_err(|_| refused())?;
        let now = Timestamp(now_ms());
        let record = state.records.get(&device).ok_or_else(refused)?;
        let guest = record.guest.as_ref().ok_or_else(refused)?;
        if state.proposals.len() >= LIMIT
            || state.slot(command).is_ok()
            || !independent(command, bot, &person)
            || !record.active(now)
            || guest.person != person
            || !guest.bots.contains(&bot)
        {
            return Err(refused());
        }
        let slot = TaskProposal {
            command,
            device,
            person,
            bot,
            created_at: now,
            expires_at: guest.expires_at,
            submitted_at: None,
            revoked_at: None,
            prompt: None,
        };
        state.proposals.push(slot.clone());
        if let Err(e) = self.save(&mut state) {
            state.proposals.pop();
            return Err(internal(e));
        }
        Ok(slot)
    }

    pub(crate) fn read_proposal(&self, command: CommandId) -> Result<TaskProposal, Refusal> {
        let state = self.state.lock().map_err(|_| refused())?;
        Ok(state.proposals[state.slot(command)?].clone())
    }

    pub(crate) fn revoke_proposal(&self, command: CommandId) -> Result<TaskProposal, Refusal> {
        let mut state = self.state.lock().map_err(|_| refused())?;
        let index = state.slot(command)?;
        if state.proposals[index].revoked_at.is_none() {
            revoke(&mut state.proposals[index], Timestamp(now_ms()));
            if let Err(e) = self.save(&mut state) {
                state.proposals[index].revoked_at = None;
                return Err(internal(e));
            }
        }
        Ok(state.proposals[index].clone())
    }

    pub(crate) fn propose(
        &self,
        conn: ConnId,
        command: CommandId,
        bot: BotId,
        prompt: String,
    ) -> Result<(), Refusal> {
        if !valid_prompt(&prompt) {
            return Err(refused());
        }
        let mut state = self.state.lock().map_err(|_| refused())?;
        let index = state.slot(command)?;
        let slot = &state.proposals[index];
        let now = Timestamp(now_ms());
        let record = state.live_guest(conn, now).ok_or_else(refused)?;
        if slot.bot != bot
            || slot.revoked_at.is_some()
            || now < slot.created_at
            || !bound(slot, record)
        {
            return Err(refused());
        }
        if let Some(previous) = &slot.prompt {
            return (previous == &prompt).then_some(()).ok_or_else(refused);
        }
        let slot = &mut state.proposals[index];
        slot.prompt = Some(prompt);
        slot.submitted_at = Some(now);
        if self.save(&mut state).is_err() {
            state.proposals[index].prompt = None;
            state.proposals[index].submitted_at = None;
            return Err(internal("could not save task proposal".into()));
        }
        Ok(())
    }
}
