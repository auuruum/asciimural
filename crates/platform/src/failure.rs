//! Why a GPU frame wasn't presented, by what it affects. Every GPU backend
//! answers each kind the same way (ADR 0031).

/// What failed. Trying again is only useful for the first two.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The window's swapchain failed (for example, Explorer destroyed the
    /// window); its device still works.
    Surface(String),
    /// The device failed; every screen it serves is affected.
    Device(String),
    /// This GPU can't run this shader; the swapchain and device still work.
    Shader(String),
    /// This GPU can't draw this kind of frame at all: it has no compute
    /// shaders, or the screen or text is beyond its limits. Nothing is
    /// broken, but only another renderer can draw it.
    Unsupported(String),
}
