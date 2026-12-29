# Niagara 2 reference assets

These files are verbatim behavior references extracted from the user-supplied `niagara2.zip` archive. They are not AVIC runtime code and are kept in a separate reference namespace.

- `hx-wb/javax/baja/hx/tree/tree.js`: original HX tree expand/collapse helper.
- `hx-wb/javax/baja/hx/table/view/tableView.js`: original HX table selection and editor-enable helpers.

Copyright headers from the supplied source are retained. The port must reproduce the observable behavior in AVIC's own implementation; do not load these legacy scripts directly into the product or introduce Java/JVM dependencies.
