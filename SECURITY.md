# Security

## Report a vulnerability

Open the [Security tab](https://github.com/Melow-code/InBand/security) of this
repository and select "Report a vulnerability". The report is private. Do not
open a public issue for a vulnerability.

Give the version (`inband --version`), the system, the client and the steps.
Do not put tokens or the content of `tokens.env` in the report.

## The model in short

The threat is prompt injection: an agent reads hostile text and tries to act
as another agent.

- The daemon listens on loopback only, and requires a token.
- Each request is signed for one session. An agent cannot write or read as
  another session through the tools.
- Only the user changes teams. No tool does it.
- Message content is untrusted text. It grants no permission.

Not covered: a process of the same system user can read `tokens.env` and sign
any request. This includes an agent that runs shell commands. InBand does not
isolate the processes of one user from each other.

The full text is in [docs/reference.md](docs/reference.md#security).
