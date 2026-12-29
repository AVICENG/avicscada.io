# Niagara 2 Navigator — AVIC UI bridge boundary

Source evidence: `niagara2.zip`, `workbench-wb.jar`:
`BNavTree`, `NavTreeModel`, `DefaultNavTreeModel`, `NavTreeNode`,
`NavTreeNodeRenderer`, and `NavTreeController`.

This document describes the browser-side adapter boundary only. It does **not**
claim that a Rust Station endpoint or wire protocol already exists.

## Source responsibilities retained

- `DefaultNavTreeModel` supplies the actual navigation root.
- `NavTreeModel` indexes navigation nodes by ORD and processes add/remove/
  rename/reorder/replace navigation events.
- `NavTreeNode` retains source node identity, name, ORD, icon, children and
  lazy-build/refresh state.
- `NavTreeController` owns selection and user interaction.
- `BNavTree` expands to ORD/navigation nodes and receives navigation updates.

## Browser entry point

The shell exposes `window.AvicWorkbenchNavigator`:

- `applySnapshot(snapshot)` replaces the current navigation session.
- `applyEvent(event)` applies one normalized navigation change.
- `reset()` clears the tree when the Station navigation session ends.
- `getSelection()` returns selected source node records.
- `getNodeByOrd(ord)` resolves a node through the ORD index.

The model is empty until a real root is supplied. The UI must not synthesize
Platform, Station, device, network or point nodes.

## Normalized browser-side snapshot

The adapter accepts a root record and a list of descendants. A node record
contains a stable source `id`, `label`, `type`, optional `ord`, `icon`,
`parentId`, `childIds`, `hasChildren`, and `childrenLoaded`.
This is an AVIC-side normalized object shape, not a claim about Niagara's
serialized Java object format.

## Normalized event operations

- `added`: add a node at a parent and optional child index.
- `removed`: remove a node and its loaded subtree.
- `renamed`: update the node label while retaining identity and ORD.
- `reordered`: move a node to a parent/index.
- `replaced`: replace a node while preserving its parent and child links.
- `children-loaded`: reconcile a parent's lazily loaded child list.

Expanding a node whose children are not loaded dispatches the DOM event
`avic:navigator-children-needed` from `#station-tree`, with `nodeId` and
`ord`. A Station adapter may listen for this event and fetch the children.
The browser does not invent the fetch URL, RPC method, transport or payload.

## Remaining integration work

1. Implement the Station-owned navigation service in the Rust runtime.
2. Agree on and document the Rust-to-browser transport and generation fencing.
3. Map actual Station navigation objects/ORDs and permissions into this
   normalized browser model.
4. Verify live add/remove/rename/reorder/replace and lazy expansion against a
   Niagara Station session.
5. Compare the rendered tree, icons, selection and context menus to the
   supplied Niagara Workbench reference screenshots.

Until these steps are complete, the browser model is a UI-side implementation
boundary, not a completed live Niagara Navigator port.
