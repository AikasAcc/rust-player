//! Local helper for scripts/sign-update.ps1. The private DER arrives only via stdin.
use ring::signature::Ed25519KeyPair;
use std::io::{self, Read};

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let (Some(message), Some(output), None) = (args.next(), args.next(), args.next()) else {
        return Err(io::Error::other("Expected message and signature paths"));
    };
    let message = std::fs::read(message)?;
    // OpenSSL exports PKCS#8 v1 without a public component. The calling
    // script separately verifies the result against the pinned public key.
    let mut der = [0u8; 48];
    let key = io::stdin().read_exact(&mut der).and_then(|()| {
        Ed25519KeyPair::from_pkcs8_maybe_unchecked(&der)
            .map_err(|_| io::Error::other("Invalid signing key"))
    });
    der.fill(0);
    std::fs::write(output, key?.sign(&message).as_ref())
}
