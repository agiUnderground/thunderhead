> [!CAUTION]
> **Not production grade.** Thunderhead is an experimental research project.
> * It can, and most likely will, destroy the system it runs on — only run it on a disposable virtual machine.
> * The LLM API provider has a realistic ability to inject malicious commands, actions or data into the ingested responses.
> * The video stream and everything else, except the API queries, are not encrypted — use an SSH tunnel for remote sessions.
> * The binary is unsigned beyond the build-provenance attestation (`gh attestation verify <file> --repo agiUnderground/thunderhead`); check the `.sha256` checksum before running it.
