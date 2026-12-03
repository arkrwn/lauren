# Profile model fallback

Lauren tries the primary route first, then up to five enabled alternatives in
the configured order. Set this per profile. Do not add an endpoint unless you
are allowed to send that profile's prompt, instructions and active history
to it. Every model uses its own credential reference. If a fallback has no
reference, Lauren does not attach the primary key.

```toml
[providers.local]
protocol = "openai_compatible"
base_url = "http://127.0.0.1:11434/v1"

[profiles.personal.fallback]
mode = "retry"
retries = 1

[[profiles.personal.fallback.models]]
provider = "local"
model = "my-local-model"
enabled = true
# Optional: api_key_env = "LAUREN_LOCAL_MODEL_KEY"
```

Use **stop** for one pass, **retry** for 1–5 extra passes, or **loop** to
repeat while the turn's 60-second deadline still allows it. A profile with
no enabled alternatives tries the primary once and stops. Extra passes use
backoff from 1 second up to 8 seconds. Only explicit 429 or 503 responses
advance the chain. A timeout, uncertain transport error, provider auth
error, or interrupted response is not automatically retried, and a stream
that has started emitting text is never replayed. This prevents double
submission when a provider might already have accepted the first request.
Profile hooks and the channel's takeover check still apply. No fallback
status is printed into the reply or JSONL deltas.

In `lauren setup`, edit **Fallback mode**, **Fallback extra passes** and
**Fallback routes**. The routes field accepts a JSON array, for example
`[{"provider":"local","model":"my-local-model","enabled":true}]`.
Provider names must already exist, and a key is a vault or environment
reference, never a raw token. Save and restart existing daemons to activate.
