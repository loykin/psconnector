# Console protocol

> Read this when: changing how the app finds, wakes, registers with or connects to the console, or what goes
> over the stream.
> Parent: [components § Console protocol](../architecture/components.md#console-protocol)

## The library's surface

- **Do** keep everything about the console inside `psconnector` and expose it through `Client` and
  `Options`. The app, the MCP server and scripts never build packets or hold the session cipher.
- **Don't** let the library know about windows, controllers or displays: it takes input and gives out
  frames, audio, pad feedback and haptics ([overview § Layers](../architecture/overview.md#layers)).

## The stream

- **Do** send everything through the stream task: it is the only writer of the socket, so input from pads,
  macros and the MCP server is encrypted in order with one key position. Two writers once made the console
  decrypt garbage (a PS button press nobody made).
- **Do** decrypt the console's packets through `StreamCipher::decrypt`, never with the raw header key
  position: the header holds only its low 32 bits, and a stream passes 4 GiB within an hour of play.
- **Do** rebuild lost video units from FEC first and ask for a key frame only when that is not enough
  (`video/fec.rs`, `video/packet.rs`).
- **Do** test loss recovery with the diagnostics switches (`PSCONNECTOR_DROP_VIDEO`, `PSCONNECTOR_NO_FEC`,
  `PSCONNECTOR_DUMP_VIDEO`; see [diagnostics](../reference/diagnostics.md#test-switches)), not by changing the code.

## Connecting

- **Do** say which setup step failed in an error (`Error::Network` names session init or session auth), and
  decide retries from the error kind (`Error::io_kind`).
- **Do** follow the official app's order and timing for each step (init, ctrl, stream, close). When the
  console refuses or misbehaves, capture our session and diff it with the official app's capture before
  changing anything else ([workflow](workflow.md#connection-problems)).
- **Do** close the session with the console when the app ends or the connection is lost, so the console is
  free for the next connect.

## Keys

- **Do** keep the RP-Registkey and RP-Key in private files (`platform::files`); **don't** log them, commit
  them or a capture that holds them.
