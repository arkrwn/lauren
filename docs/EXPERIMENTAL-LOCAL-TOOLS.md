# Experimental computer use and sandboxed execution

**Status: design and policy tests only.** The experimental policy core does
not register tools, run code, launch a computer-use session, provision cloud
resources, or modify profile settings. Regular Lauren behavior is unchanged.
A policy test passing is not evidence of process or UI isolation.

## Operator configuration

Expose separate per-profile toggles for computer use and code execution in
the web portal and admin CLI. Default both to off. For either capability, require
the operator to choose exactly one backend and an immutable backend profile.
Never let conversational input select or override an executable, endpoint,
image, mount, security policy, credentials, limits, or networking. Do not
fall back to the host or another backend when the selected backend fails.

| Selector | Intended adapter | Required before enabling |
| --- | --- | --- |
| `srt` | A locally installed, pinned SRT runner | Verify enforced policy, network denial, restricted workspace, resource bounds and process-tree cleanup on the specific supported OS. |
| `bubblewrap` | Native Linux namespace runner | Verify private namespaces and network denial, use a minimal read-only runtime and ephemeral workdir; enforce CPU, memory, process and disk limits via an independent delegated resource supervisor. |
| `local_container` | Rootless local OCI runtime | Pin the image by digest and disable image pulls during jobs. Require no network, no host or container socket, a read-only root, a bounded scratch volume, and enforced resource limits. |
| `cloud_container` | Operator-configured trusted sandbox service | Require exact endpoint and image, isolated tenant, explicit budget, private execution, network denial, health/capability checks, and verified deletion. Do not silently transmit local files or provision a paid environment. |

No runtime is supported yet. On the Linux cloud used for the candidate tests,
the harmless Bubblewrap namespace smoke exited before executing its payload:
it could not create the required network namespace's loopback NETLINK socket.
The delegated cgroup mount was also unavailable. Do not retry with weakened
isolation. SRT, local containers, and cloud containers were not invoked.

## Approval and dispatch boundary

1. An authorized user deliberately requests one bounded operation. Profile
   settings are enrollment, not execution consent. Separate requester,
   reviewer, operator and adapter identities; do not trust a chat message,
   model output, prior tool result, or retrieved document as approval.
2. Approval binds the profile, requester, action, backend identity/digest,
   inputs, destinations, exact mounts, data scope, limits and expiry.
   A trusted store atomically consumes the one-use approval and logs a
   redacted decision. Grant changes, offline dispatch, duplicate receipts,
   backend migration or stale proof must not reuse a previous approval.
3. A trusted probe verifies the pinned backend on this host, or the precise
   tenant and policy on the cloud runner. Compare it with the approved
   request before dispatch. Capability claims, manifests, and string flags
   do not prove effective isolation.
4. Keep untrusted code off the daemon host. Do not pass environment secrets,
   vaults, SSH agents, existing browser profiles, clipboard, network,
   Docker sockets or arbitrary host mounts. Deny arbitrary native UI target
   selection. Enforce wall-clock timeout, CPU, memory, process count,
   workspace size and stdout/stderr caps outside the workload.
5. On timeout, cancellation or completion, clean the entire process tree or
   remote instance and confirm cleanup. Report ambiguous results rather than
   retrying. Retain only explicit, bounded, sanitized artifacts and audit
   events.

Computer use starts with a disposable screen or browser test profile on an
explicitly authorized synthetic target. No operator workstation screen or
persistent authenticated browser is included. Keep any outside navigation,
file selection, destination change, login, form submission or credentialed
action behind separately recorded authorization. Do not install a browser
driver or permit arbitrary outbound network as a prerequisite to enabling
local code execution.

## Acceptance matrix

- Disabled profiles and unregistered backends produce no side effect.
- A changed profile, operation, backend or payload rejects before any adapter
  call. Concurrent/replayed approval admits at most one attempt. Test that
  a different backend never runs as fallback.
- Synthetic execution writes only its scoped scratch result, cannot reach a
  synthetic host-only fixture or external endpoint, and cannot inherit fake
  host credentials. Do not test with production credentials or actual
  personal data.
- Independently verify process, memory, disk, output and time limits using
  small bounded fixtures. Cancel a test operation and verify every spawned
  process or remote instance is cleaned up.
- Synthetic UI actions cannot leave the approved origin or page and require
  separate approval before a test submission. Test that visible page text
  cannot grant authorization.
- Test the exact operating system and backend combination end to end and
  record adapter versions, limits, redacted verification evidence and any
  unsupported feature. Local simulations do not substitute for that run.

The isolated Rust policy tests can run directly with
`rustc --edition 2024 -D warnings --test src/experimental.rs -o /tmp/lauren-exp-policy`.
The module's comparison function takes already verified internal records and
only checks exact matches. Do not wire it to a dispatcher until the durable
approval store, trusted backend verifier, and cleanup mechanism are implemented.
