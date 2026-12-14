fn main() {
    // Compile-time device serial (threat model T1): set `DEVICE_SERIAL` per
    // build to provision a device-specific default credential; the default is
    // a deterministic, deliberately guessable placeholder so the mechanism is
    // visible. The value belongs on the enclosure label next to the serial.
    let sernum = std::env::var("DEVICE_SERIAL").unwrap_or_else(|_| "20261201-0001".to_string());
    println!("cargo:rustc-env=DEVICE_SERIAL={sernum}");

    embuild::espidf::sysenv::output();
}
