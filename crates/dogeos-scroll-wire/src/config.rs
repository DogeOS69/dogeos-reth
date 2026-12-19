/// Configuration for the inherited `scroll/1` protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollWireConfig {
    connect_unsupported_peer: bool,
    authorized_signer: Option<alloy_primitives::Address>,
}

impl ScrollWireConfig {
    pub const fn new(connect_unsupported_peer: bool) -> Self {
        Self {
            connect_unsupported_peer,
            authorized_signer: None,
        }
    }

    pub const fn connect_unsupported_peer(&self) -> bool {
        self.connect_unsupported_peer
    }

    /// Configure the same signer enforced by the importer, before block queue admission.
    pub const fn with_authorized_signer(
        mut self,
        signer: Option<alloy_primitives::Address>,
    ) -> Self {
        self.authorized_signer = signer;
        self
    }

    pub const fn authorized_signer(&self) -> Option<alloy_primitives::Address> {
        self.authorized_signer
    }
}
