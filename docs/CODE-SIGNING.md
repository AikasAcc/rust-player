# Code signing policy

Rust Player v0.12.3 and earlier Windows releases are unsigned. The project is seeking free Windows code signing through [SignPath.io](https://signpath.io/) and the [SignPath Foundation](https://signpath.org/). Acceptance is pending. No existing binary is covered by this application.

## Scope and roles

- Author, committer and reviewer — [AikasAcc](https://github.com/AikasAcc)
- Signing approver — [AikasAcc](https://github.com/AikasAcc)

Only this repository's own Rust Player Windows executable, built from reviewed source in GitHub Actions, is eligible for submission. The maintainer reviews external contributions, including build scripts and workflow changes, before merging. Signing requires multi-factor authentication on GitHub and SignPath and manual approval of each request against the intended commit and version.

## Distribution

After approval, the release process must verify the Authenticode signature and product metadata, package the signed executable in the portable ZIP, and regenerate both SHA-256 files. The updater and ZIP must contain identical executable bytes. Linux artifacts are outside this policy.

Users can check **Properties → Digital Signatures** on the extracted executable and compare the SHA-256 hash with the corresponding release checksum. A checksum alone does not establish a publisher's identity.

See the [Privacy policy](PRIVACY.md) and [release history](https://github.com/AikasAcc/rust-player/releases).
