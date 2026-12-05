# PsConnector documentation

Each kind of document has one home. Put new text in the file whose question it answers.

| Where | Kind | Answers | Changes when |
|---|---|---|---|
| [`architecture.md`](architecture.md) | Explanation | How is the program shaped? Which purpose owns what, behind which interface? | A purpose, an interface or a stage changes |
| [`playbooks/`](playbooks/) | Rules | When I change X, which rules must the code follow? | A rule is added, changed or removed |
| [`decisions/`](decisions/) | ADR | What did we decide, when, and what did we give up? | Never edited once accepted; a new ADR supersedes it |

## Where to start

- **Deciding where a change belongs**: [architecture](architecture.md), the root of the tree.
- **Changing the window** (a screen, a control, a setting, wording): [UI playbook](playbooks/ui.md).
- **Changing how video goes through the stages** (a codec, a decoder output, an upscaler):
  [video playbook](playbooks/video.md).
- **Why the window is laid out as it is**: [decisions](decisions/README.md).

## Rules for this directory

1. **One home per fact.** `architecture.md` is the root; each playbook names its parent section in it with a
   `> Parent:` line, refines it and never contradicts it (when they disagree, the parent wins). Accepted ADRs
   sit above both. If two documents would state the same rule, keep it in one and link to it.
2. **Playbooks are rules.** Each one starts with `> Read this when:` and `> Parent:`, and states rules as
   "do / don't, because", with the code that carries them. A rule a test or script checks names that check.
3. **Decisions are ADRs.** A choice between real alternatives that constrains later work gets a numbered ADR
   (context, decision, alternatives, consequences). Don't rewrite an accepted one; supersede it.
4. **Same change.** A change that breaks a documented rule updates the document in the same commit.
5. **English, no working notes.** Measurements, plans and reviews stay out of the repository; a finding that
   must outlive them becomes a test, a rule or an ADR.
