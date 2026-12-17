//! botd ids for a provider's native item and request ids.
//!
//! Each is a name-based UUID (version 5) of the thread, the turn and the
//! native id, so an adapter that sees the same native item twice names the
//! same domain item. The scope is the turn, not the thread alone: providers
//! number their items and requests per process, and a thread outlives its
//! processes, so a later turn in a new process reuses native ids an earlier
//! turn had. A turn runs in one session, so within a turn a native id names
//! one thing. The thread is part of the name because clients mint turn ids
//! per thread: two threads may hold a turn with the same id.

use botd_domain::{ItemId, RequestId, ThreadId, TurnId};
use uuid::Uuid;

const ITEM: Uuid = Uuid::from_u128(0x7479_7433_2d69_7465_6d00_0000_0000_0001);
const REQUEST: Uuid = Uuid::from_u128(0x7479_7433_2d72_6571_7565_7374_0000_0001);

/// The item a turn's native item id names.
pub fn item(thread: ThreadId, turn: TurnId, native: &str) -> ItemId {
    ItemId::from_uuid(Uuid::new_v5(&ITEM, &name(thread, turn, native)))
}

/// The request a turn's native request id names.
pub fn request(thread: ThreadId, turn: TurnId, native: &str) -> RequestId {
    RequestId::from_uuid(Uuid::new_v5(&REQUEST, &name(thread, turn, native)))
}

fn name(thread: ThreadId, turn: TurnId, native: &str) -> Vec<u8> {
    let mut bytes = thread.as_uuid().as_bytes().to_vec();
    bytes.extend_from_slice(turn.as_uuid().as_bytes());
    bytes.extend_from_slice(native.as_bytes());
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_native_id_reused_by_a_later_turn_names_another_request_and_item() {
        let thread = ThreadId::from_u128(7);
        let (first, second) = (TurnId::from_u128(1), TurnId::from_u128(2));
        assert_ne!(request(thread, first, "r1"), request(thread, second, "r1"));
        assert_ne!(item(thread, first, "i1"), item(thread, second, "i1"));
        assert_eq!(request(thread, first, "r1"), request(thread, first, "r1"));
    }

    #[test]
    fn the_same_turn_id_on_two_threads_names_other_requests_and_items() {
        let turn = TurnId::from_u128(1);
        let (a, b) = (ThreadId::from_u128(7), ThreadId::from_u128(8));
        assert_ne!(request(a, turn, "r1"), request(b, turn, "r1"));
        assert_ne!(item(a, turn, "i1"), item(b, turn, "i1"));
    }
}
