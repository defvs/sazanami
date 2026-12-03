//! Where samples go (to come): the default audio device, or a null sink when there is none.

/// Which output the engine uses.
pub enum Choice {
    Device,
    #[allow(dead_code)]
    Null,
}

/// The output to use.
pub fn choice() -> Choice {
    Choice::Device
}
