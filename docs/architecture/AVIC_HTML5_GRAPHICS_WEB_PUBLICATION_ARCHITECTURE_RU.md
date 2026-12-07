# AVIC HTML5 Graphics and Web Publication Architecture

**Status:** Ratified architectural decision; implementation is staged and not implied by this document.

## 1. Decision

AVIC Graphics is a first-class engineering subsystem in the shared AVIC project and Station model. Its authoring editor and its published browser runtime are separate tools/modes.

AVIC adopts the useful Niagara separation between engineering Workbench, graphic-page authoring, and browser delivery, but uses an HTML5-native implementation. AVIC does not adopt the proprietary Niagara Px format or depend on legacy Java presentation components.

## 2. Three distinct layers

### 2.1 Graphics Editor

- A dedicated HTML5/JavaScript editor inside AVIC Engineering Workbench.
- Opened from the common project tree under Station → Graphics → Pages.
- Separate from the FBD editor, with its own canvas, palette, inspector, layers, symbol library and page properties.
- Uses the same Rust Engineering API and canonical point identities as FBD and other engineering services.

### 2.2 Canonical Graphic Page Model

Rust Engineering Core owns the authoritative typed model:

- GraphicPage and stable page/object IDs;
- GraphicObject instances, geometry, z-order, layers and typed properties;
- symbol definitions/references and asset references;
- PointBinding references to canonical Station Point IDs;
- animation, visibility, formatting and interaction definitions;
- validation, revisions, permissions, audit and artifact generation metadata.

The authoritative source is this model, not hand-edited HTML, CSS or JavaScript. HTML5 files are deterministic build outputs.

### 2.3 AVIC Web Runtime

- AVIC Web Server serves published immutable page artifacts to standard browsers.
- Desktop, tablet and mobile clients use the same browser delivery model.
- Runtime data is delivered over an authenticated, versioned real-time channel such as WebSocket or an equivalent transport.
- The browser renders; it does not own the engineering model, protocol drivers or command authority.

## 3. Project tree

```text
Station
├── Networks
├── Devices
│   └── Points
├── Equipment
├── FBD
│   └── Pages
├── Graphics
│   ├── Pages
│   ├── Templates
│   ├── Symbols
│   └── Assets
└── Services
    ├── Alarms
    ├── History
    ├── Schedules
    └── Notifications
```

Graphics is a distinct engineering editor and resource domain. It is not merged into FBD. Generic web application pages and process mimic pages must also remain distinct.

## 4. URL and network publication

- A published page has a stable route, for example `/graphics/ahu-01`.
- The route identifies a publication endpoint; it is not a second source definition of the page.
- AVIC must work on a local network by IP address or local host name without Internet access or public DNS.
- A configured DNS domain and HTTPS/reverse-proxy deployment are optional deployment choices.
- Domain names, IP addresses and external URLs are deployment configuration, not engineering object identity.
- Authentication, authorization, TLS policy, session lifecycle and origin/security policy are enforced by AVIC Web Server and Security services.

Examples:

- Local: `http://10.10.10.100/graphics/ahu-01`
- Domain: `https://avic.company.com/graphics/ahu-01`

## 5. Shared point model and live runtime

A Station Point is created once and referenced by all consumers. The same canonical point may be used by FBD, Graphics, alarms, history, schedules, command workflows and AI-assisted engineering.

Live values are a runtime overlay, not static Graphic Page configuration. Runtime updates carry at least point identity, value, timestamp, quality, source/session and artifact-generation context. Stale, bad, offline and uncertain quality states must be visible to the operator and must not be silently presented as good data.

## 6. Command and security boundary

- Browser JavaScript must never communicate directly with C protocol workers or bypass Rust command authority.
- Every operator write is a typed request to the Rust Command Engine.
- The command path enforces lease, arbitration/ownership and validation (LEASE → ARB → VALID), including quality/freshness, interlocks and active generation/epoch fencing.
- API acceptance and worker/device ACK are not proof of physical actuation; readback confirmation remains a separate state.
- Browser sessions and page capabilities do not grant implicit control authority.

## 7. Immutable build and deployment

- A validated Graphic Page Model is compiled into an immutable Graphic Page Artifact.
- Publication binds the page artifact to a Station and Artifact ID/Generation.
- Page assets and runtime point bindings must use a compatible active generation; mixed-generation execution is rejected.
- Rollback and promotion select immutable artifacts rather than mutating a live page in place.
- Published HTML/CSS/JS/SVG and assets are generated outputs and can be rebuilt from the canonical model.

## 8. Implementation sequence

1. Define versioned Rust schemas for GraphicPage, GraphicObject, Symbol, Asset and PointBinding.
2. Extend the Rust Engineering Tree projection with persisted Graphics resources only; do not fabricate nodes.
3. Implement typed create/update/move/copy/delete operations with stable IDs, revision/CAS, RBAC and audit.
4. Implement a safe symbol and asset library, including SVG sanitization and resource policy.
5. Implement the HTML5/JavaScript Graphics Editor on the Rust Engineering API.
6. Implement deterministic validation, compilation and immutable Graphic Page Artifacts.
7. Implement AVIC Web Server publication routes, local-IP/host configuration, optional domain/HTTPS and authentication.
8. Implement the authenticated live-data channel and runtime quality overlay.
9. Integrate operator interactions through the Rust Command Engine only.
10. Validate with Windows/Linux CI, browser automation, security tests, generation-consistency tests and hardware-in-the-loop tests for physical commands.

## 9. Acceptance criteria

- An engineer can create and edit a page from the shared project tree.
- The editor persists a canonical Rust-owned model; reopening the editor restores that model.
- A validated model builds to an immutable artifact and is published at a stable route.
- The page is accessible on a local IP/host without Internet and through an optional configured domain.
- Point bindings resolve to canonical Station Point IDs and display live value, timestamp and quality.
- Browser interactions cannot bypass the Rust Command Engine.
- Runtime and page artifacts cannot be mixed across incompatible generations.
- The implementation introduces no Python runtime or Python web-server dependency.
- Production readiness is not claimed until required CI, browser, security, deployment and hardware acceptance tests pass.

## 10. Implementation status

This document records the target architecture and acceptance contract only. It does not assert that the Graphics Editor, Graphic Page model, artifact builder, Web Server publication pipeline, live-data channel or command integration are already implemented.