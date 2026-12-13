# The psconnector library

`psconnector` is the Remote Play client itself: finding and waking the console, pairing, the session, the
encrypted stream, controller input, and video and audio decoding. The window, the MCP server and macros are
built on it. How the parts fit together is in [architecture](../architecture/README.md).

## Using it

```rust
use psconnector::{Button, Client};

let client = Client::connect(ps5_address, Default::default()).await?;
client.tap(Button::Cross, std::time::Duration::from_millis(80)).await;

if let Some(frame) = client.frame() {
    println!("{}x{}", frame.width, frame.height);
}

// With Options { audio: true, .. }, client.take_audio() gives 10 ms chunks of 16-bit PCM.
// The console sees a DualSense; what it sends back for the pad:
let mut feedback = client.pad_feedback(); // rumble, trigger effects, light bar
let haptics = client.take_haptics(); // 16-bit stereo PCM at 3000 Hz
client.trigger(true, 0.5); // R2 half pulled; client.motion(..) for the gyro

client.close().await;
```

The public API is `Client`, `Button`, `Frame`, `Audio`, `Options`, `StreamConfig`, `Phase` and `Error`, plus
the `ddp` (status, wake) and `profile` (pairing) modules. Errors are one enum, so a caller can tell
`Error::Busy` (another device is connected) from `Error::NotOn` (the console is asleep).

Only the stream task writes to the socket. Input from the pad, macros and the MCP server goes to it over a
channel, so every packet is encrypted in order with one key position.

## Command-line tool

`rp` is for checking things by hand:

```bash
cargo run --release -p psconnector --example rp -- <PS5-IP> status
```

It knows `discover`, `login`, `<host> register <PIN>`, `status`, `wake`, `connect [secs]`, `tap <button>...`,
`snap [file]` and `standby`. Use `--release`: video decoding is slow in debug builds.

## Modules

| Module | What it does |
|---|---|
| `net::ddp` | Console status and wake up (UDP 9302) |
| `net::session` | Session setup and the control channel (TCP 9295) |
| `crypto::rpcrypt` | Encryption during session setup (AES-CFB) |
| `stream` | The Takion connection and the send task (UDP 9296) |
| `net::takion` | Takion packets |
| `net::proto` | Takion protobuf messages |
| `crypto::gkcrypt` | Stream encryption (ECDH, key stream, GMAC) |
| `controller` | Button events and stick state |
| `video` | Frame assembly with FEC recovery, decoders (VideoToolbox on macOS, openh264 elsewhere) |
| `audio` | Audio packets, loss recovery, the Opus decoder thread |
| `account::psn` | PSN sign-in and the account id |
| `account::register` | Pairing with a console by PIN |
| `account::profile` | Pairing data, also read from pyremoteplay's profile |
