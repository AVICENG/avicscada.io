# AVIC — Niagara 5 Workbench parity baseline

Status: audit baseline only. This document is not a claim of Niagara 5 compliance.

## Reference rule

The product reference is **Niagara 5 only**. Niagara 4 / EC-Net 4 / NiagaraAX manuals may help explain inherited concepts, but they are not accepted as proof of Niagara 5 appearance or behavior.

Official Tridium Niagara 5 feature page:
https://www.tridium.com/us/en/Learn/about-us/niagara-timeline

Tridium currently identifies these Niagara 5 changes: Workbench UI/UX enhancements including Dark Mode; remote Niagara access directly through Workbench; Remote Software Management; Java 25 platform foundation; mandatory software-module and program-code signing. These are Niagara 5-specific verification targets.

## Existing AVIC baseline inspected

Source: `AVIC_Core_1_0_Build_0_111_Station_Transfer_Engine_dev111/avic_core/ui/static/index.html` on `main`.

Observed in source:
- A substantial existing HTML Workbench-like application already exists (not a blank project).
- Its top area includes an AVIC brand/header, a custom menu bar, global search, scenario button and role selector.
- Its menu groups are custom AVIC categories: File, Project, Station, Network, Devices, Points, Engineering, Schedules, Alarms, Platform and Window.
- Its layout includes a left application rail and tree, central context bar/tabs/work area, an Inspector dock and a bottom status strip.
- The CSS contains many rounded controls/cards/panels (border-radius values), conflicting with the user's explicit square-corner requirement.
- The role selector explicitly reports that the selected profile is demonstrative and server RBAC is not connected.
- Some actions explicitly report that persistence or integration is not connected. Therefore the screen must not be represented as a complete connected SCADA.
- Existing separate files include `logic.html`, `pages.html`, `graphics.html`, and `repository.html`; these must be audited and preserved, not replaced by a parallel shell.

## Parity matrix — evidence status

| Niagara 5 area | AVIC evidence observed | Status |
|---|---|---|
| Workbench shell / layout | Existing `index.html` shell, but custom layout | Audit required |
| MenuBar | Custom AVIC menu groups, not yet mapped to Niagara 5 menus | Mismatch / audit |
| Context-sensitive ToolBar | Not verified as Niagara 5-equivalent | Unverified |
| LocatorBar / active ORD | Existing context bar is not proof of a Niagara locator/ORD implementation | Unverified |
| View Selector | Not verified | Unverified |
| Nav sidebar | Existing project tree; exact Niagara 5 Nav behavior not verified | Audit required |
| Palette sidebar | Not verified as a Niagara 5 Palette | Unverified |
| View pane / tabs | Existing tabs; Niagara 5 behavior not verified | Audit required |
| Console | Existing bottom status strip is not a Niagara Console | Missing / mismatch |
| Context menus | Existing entity menus; exact Niagara 5 context behavior not verified | Audit required |
| Px Editor sidebars | Existing Inspector is not proof of Px Editor panels | Unverified |
| Niagara 5 Dark Mode | No parity evidence captured in this baseline | Unverified |
| Remote Niagara access from Workbench | No parity evidence captured | Unverified |
| Remote Software Management | No parity evidence captured | Unverified |
| Module/program signing workflow | No parity evidence captured | Unverified |

## Immediate correction rules

1. Do not build another standalone Workbench shell.
2. Do not invent menu names, panes, tree branches, commands, or sample equipment.
3. Do not rename the current Inspector to Console. They are different concepts.
4. Preserve existing AVIC functionality while mapping each actual Niagara 5 view/action to an AVIC implementation.
5. Apply square corners throughout the engineering UI.
6. Keep Python out of the product, UI, runtime, tests, and CI.
7. Mark a parity item complete only after implementation and a reproducible test or screenshot demonstrate it.

## Required evidence before claiming visual parity

A Niagara 5 reference capture or official Niagara 5 documentation is required for each detailed screen/menu being copied. The public Tridium feature page confirms the Niagara 5 release-level changes, but does not document every Workbench menu or screen. Older Niagara 4 manuals are explicitly insufficient to close that evidence gap.

Next implementation sequence:
1. Obtain/inspect Niagara 5 reference captures for the actual Workbench shell and active views.
2. Compare the existing AVIC shell and existing editors against those captures.
3. Change the existing AVIC shell in place; do not create a replacement application.
4. Capture actual running AVIC screenshots and attach them to the code review.


## Work completed after baseline

Commit sequence on this audit branch:
- `fe0cb35` — square geometry override added to the existing main Workbench shell.
- `b171d07` — square geometry override added to the existing FBD editor; circular signal ports are intentionally preserved.
- `c847dd3` — square geometry override added to the Pages editor.
- `f9aaeef` — square geometry override added to the Graphics editor.
- `48f9884` — square geometry override added to the Repository editor.

These are targeted CSS changes to existing files, not a replacement UI. They address the explicitly requested rectangular engineering controls, panels, cards, menus, editor blocks and frames. They do not establish Niagara 5 visual parity.

## Niagara 5-only release facts verified from Tridium

Tridium's Niagara feature timeline identifies the Niagara 5 release-specific targets:
- Workbench UI/UX enhancements including Dark Mode.
- Direct remote Niagara access through Workbench.
- Remote Software Management.
- Java 25 platform foundation.
- Mandatory software module and program-code signing.

Source: https://www.tridium.com/us/en/Learn/about-us/niagara-timeline

The public release timeline does not document detailed Workbench menu layouts or every editor screen. Therefore detailed menu/screen parity remains unverified until a Niagara 5-specific reference capture or official Niagara 5 documentation is obtained. Niagara 4 documentation is not used to close these rows.
