// Same-IR state repair: migration bodies are absent from ir_hash. The marker is bumped exactly
// once; the explicit old layout keeps step_size unchanged.
patch marker base #{{ir_hash}} {
    migrate MarkState#{{type_hash:MarkState}} -> MarkState (old) {
        return MarkState { marker: old.marker + 1, ..old };
    }
}
