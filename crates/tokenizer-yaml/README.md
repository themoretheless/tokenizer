# themoretheless-tokenizer-yaml

**Full** YAML 1.2 plugin: a lossless lexer, a recovering parser, and a borrowing
AST (`Document` / `Node` / `Mapping` / `Sequence`) that keeps anchors, tags,
aliases and block-scalar styles. Line breaks stay significant tokens because
YAML delimits nodes with line structure.

It depends on `themoretheless-tokenizer-core` only for the host contract
(`LanguageDescriptor`, `HostLanguage`, `HostTokenization`, `Span`); the grammar,
AST and diagnostics are YAML's own, so the engine can advertise `VALIDATE`.
