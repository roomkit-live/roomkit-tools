# roomkit-tools-secrets

An agent names a password with a reference such as `secret://portal/password`.
The host decides where each one can be used and reads its value when it is
needed. The model never gets the value. Keep the values in the system keychain
(`keychain` feature), in 1Password (`one-password` feature) or in your own store.
See the [secrets guide](../../guide/secrets.md).
