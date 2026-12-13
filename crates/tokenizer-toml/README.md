# themoretheless-tokenizer-toml

**Full** TOML 1.0 plugin: a lossless lexer, a recovering parser, and a borrowing
AST (`Document` / `Table` / `ArrayOfTables` / `Value`) that preserves key
segments, date-time kinds and string styles.

It depends on `themoretheless-tokenizer-core` only for the host contract
(`LanguageDescriptor`, `HostLanguage`, `HostTokenization`, `Span`,
`LineIndex`); the grammar, AST and diagnostics are TOML's own, so the engine can
advertise `VALIDATE`.
