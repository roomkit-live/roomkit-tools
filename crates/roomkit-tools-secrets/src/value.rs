use std::fmt;
use zeroize::Zeroizing;

/// A password or another value that must not be shown. It cannot be printed,
/// copied or serialized, and its memory is cleared when it is dropped. The code
/// that uses it can still make copies: keep them short-lived.
pub struct SecretValue(Zeroizing<String>);

impl SecretValue {
    /// Take ownership of a value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(Zeroizing::new(value.into()))
    }

    /// The text itself, for the code that delivers it. Never log it or return
    /// it from a tool.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretValue(hidden)")
    }
}
