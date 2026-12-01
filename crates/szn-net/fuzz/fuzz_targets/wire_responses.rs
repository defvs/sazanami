//! Every §9 response decoder, on any bytes: no panic, and what decodes encodes back to the same message.

#![no_main]

use libfuzzer_sys::fuzz_target;
use szn_net::wire::{AudioResponse, BlobResponse, FeedResponse, HaveResponse, Message, RecsResponse, decode, encode};

fn round<M: Message + PartialEq + std::fmt::Debug>(data: &[u8]) {
    if let Ok(m) = decode::<M>(data) {
        assert_eq!(decode::<M>(&encode(&m)).unwrap(), m);
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&which, rest)) = data.split_first() else { return };
    match which % 5 {
        0 => round::<FeedResponse>(rest),
        1 => round::<RecsResponse>(rest),
        2 => round::<HaveResponse>(rest),
        3 => round::<AudioResponse>(rest),
        _ => round::<BlobResponse>(rest),
    }
});
