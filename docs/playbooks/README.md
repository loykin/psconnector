# Playbooks

Rules for changing PsConnector, one file per area. Each starts with `> Read this when:` and `> Parent:` (its
node in [components](../architecture/components.md), or the [architecture root](../architecture/README.md));
see [docs/README.md](../README.md) rule 1.

| Playbook | Read this when |
|---|---|
| [workflow](workflow.md) | Starting any task, diagnosing a failure, deciding whether a change is done, or about to try something on the console, a controller or the display |
| [ui](ui.md) | Adding or moving a control, a setting, a panel or a screen, or writing UI text |
| [video](video.md) | Diagnosing a video failure, or adding a codec, decoder output, upscaler, stage branch or stream-dependent setting |
| [input](input.md) | Adding a kind of controller, a button mapping, or something a pad plays |
| [protocol](protocol.md) | Changing how the app finds, wakes, registers with or connects to the console, or what goes over the stream |
| [platform](platform.md) | Adding an operating system, a system feature, or code that differs between systems |
| [writing](writing.md) | Writing anything: a reply, a document, a commit message, UI text |
