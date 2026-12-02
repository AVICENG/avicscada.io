# DEV428 — MS/TP queued-frame test fixture correction

- Updated the existing queued confirmed-transmission test to provide the now-required DATA_EXPECTING_REPLY frame type.
- Updated the invalid-destination negative test with an otherwise valid outbound data frame type, so it exercises the destination rejection rather than failing earlier on missing frame metadata.
- No production behavior changed.
- Exact-head CTest/CI still required; no test pass claimed.
