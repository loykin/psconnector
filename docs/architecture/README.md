# Architecture: start here

> Read this when: starting any task, or deciding where a change belongs.

This is the root (L0) of the documentation tree. It links down and states nothing that a lower level owns.

## Direction

PsConnector plays a PS5 over Remote Play on a computer: a library that speaks the console's protocol, and a
native app around it (window, rendering, sound, controllers, macros). It is built from **purposes**, each an
interface with **implementations** plugged in behind it, so that a new device, technique or operating system
is a new implementation rather than a change threaded through the code that uses it. The principles and the
rules that follow from them are in the [overview](overview.md); what each part owns and what passes between
parts is in [components](components.md).

Where it stands and what comes next are the [steps](overview.md#direction-and-steps): done, then next, kept
current by each change and by the [structure review](../playbooks/workflow.md#structure-review).

## Documentation tree

Each level refines its parent and never contradicts it; when they disagree, the parent wins
([docs/README.md](../README.md) rule 1).

```text
L0  architecture/README.md (this file) + overview.md (principles, rules, layers)
L1  components.md nodes                      L2 leaves (playbooks)
    ├─ #video-pipeline                       video.md
    ├─ #controllers                          input.md
    ├─ #window                               ui.md
    ├─ #console-protocol                     protocol.md
    ├─ #platform-code                        platform.md
    └─ #sound-and-haptics, #other-purposes
    how to work on any of them               workflow.md
```

Decisions that constrain the tree are ADRs in [decisions/](../decisions/README.md); they sit above both
levels until superseded.

## Where a change goes

| The change | Start at |
|---|---|
| A codec, decoder output, upscaler or another branch of the video path | [components § Video pipeline](components.md#video-pipeline), then [video](../playbooks/video.md) |
| A kind of controller, or what a pad plays | [components § Controllers](components.md#controllers), then [input](../playbooks/input.md) |
| A control, setting, panel or screen | [components § Window](components.md#window), then [ui](../playbooks/ui.md) |
| Connecting, the session, the stream's packets | [components § Console protocol](components.md#console-protocol), then [protocol](../playbooks/protocol.md) |
| Another operating system, or a system feature | [components § Platform code](components.md#platform-code), then [platform](../playbooks/platform.md) |
| Anything: how to verify it and what never to try on real hardware | [workflow](../playbooks/workflow.md) |
