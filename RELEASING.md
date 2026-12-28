# Releasing

All systems share one version number.

1. Change the version in `Cargo.toml` and run `cargo build`, so `Cargo.lock` follows. Merge that.
2. Push a tag with the same number, such as `v1.2.0`.
3. GitHub tests everything and builds each system, the Linux app included, then waits for the owner to approve.
4. Once approved, it signs the Mac downloads, has Apple notarize them and publishes the release.

Versions below 1.0 are titled as a beta. If anything fails, nothing is published. To try it all without publishing, run the Release workflow by hand from the
Actions tab.

## Secrets

These are in the `release` environment, in the repository's settings:

| Name | Value |
|---|---|
| `DEVELOPER_ID_P12` | The Developer ID Application certificate and its key, as a .p12 in base64 |
| `DEVELOPER_ID_PASSWORD` | The password chosen for that .p12 |
| `ASC_KEY_P8` | The whole text of an App Store Connect team key |
| `ASC_KEY_ID` | That key's ID |
| `ASC_ISSUER_ID` | The issuer ID shown above the keys |
