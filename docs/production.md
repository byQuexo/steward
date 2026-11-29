# Taking Steward to production inside a company

Steward is the demo application for Warden. It already has the hard parts that an internal
assistant needs: per-user authorization on every tool call, human approval for writes, token
exchange instead of token forwarding, a hash-chained audit, budgets and a kill switch. What it
lacks for production is mostly operational: durable state, high availability, real connectors
and the organisational work around an AI system that acts in employees' names.

This guide gives the target setup, a phased rollout, a readiness checklist and the remaining
engineering work, ordered by priority. Items marked **done** are already in this repository.

## 1. Target setup

```text
            Browser ──HTTPS──► Ingress / reverse proxy (TLS, WAF, rate limits)
                                   │
                                   ▼
   Company IdP (Entra ID, Okta, Keycloak) ◄──OIDC──  Steward BFF + orchestrator   (1 replica, see §5)
                                   │                     │ user token only
                     warden sts ◄──┤                     ▼
         (token exchange, act chains)          Warden gateway ── audit ──► SIEM
                                   │                     │ exchanged token per upstream
                    A2A proxy ─► research / action agents│
                                                         ▼
                              MCP servers on an internal network (HR, CRM, tickets, docs …)
                                                         │
                                         Model provider (EU region, no training on data)
```

- **Identity.** Steward is a confidential OIDC client (code flow with PKCE). Users, roles and
  attributes (unit, tenant, team) come from the company IdP. Map IdP groups to the roles in
  `warden/policy.yaml`. The token service (`warden sts`) trusts the IdP and is the only issuer
  of delegation and test-as tokens.
- **Network.** Only the gateway reaches MCP servers (the compose `tools` network is internal,
  and `deploy/network-test.sh` proves it). Steward reaches the outside world only for the model
  API; allow-list that egress.
- **Models.** Use a provider under a data processing agreement, in an EU region, with training
  on customer data contractually excluded (Azure OpenAI, AWS Bedrock, Google Vertex or
  Anthropic/OpenAI enterprise terms). Any rig provider works in `models.yaml`; an in-house
  model (`ollama/…`, vLLM with an OpenAI-compatible endpoint) keeps data on premises.
- **Observability.** JSON logs (`STEWARD_LOG_FORMAT=json`, **done**), OpenTelemetry spans for
  every model call (`otlp_traces`), the gateway's audit files shipped to the SIEM, `/health`
  (liveness) and `/ready` (gateway reachable, **done**).

## 2. Rollout in phases

| Phase | Scope | Exit criteria |
|---|---|---|
| **0. Groundwork** (2–4 weeks) | Security review and threat model sign-off ([threat-model.md](threat-model.md)); data protection impact assessment (DPIA); works council agreement where one exists (in Germany, a system that can monitor employees needs co-determination under § 87 (1) no. 6 BetrVG); model provider contract; IdP client and group mapping | Signed DPIA and works council agreement; pen test scheduled |
| **1. Read-only pilot** (4–6 weeks) | One team, document Q&A with citations and read-only connectors; writes disabled by policy or with the kill switch at `writes` | Quality eval on the team's real questions (see §4); no unverified citations; users rate the answers |
| **2. Writes with approvals** | The same team; writes enabled, all with the user's own confirmation (`confirm_first`), large or risky ones with approvers or four eyes | Weeks without an unapproved write in the audit; approvers answer within the timeout |
| **3. Broader rollout** | More teams and connectors, one profile per business area or one shared profile | Durable state and HA (§5) done; on-call runbook; budget alerts |

Expand only when the previous phase's evidence is in. Every new connector goes in with its
policy and security cases in the same pull request (§3, "Policy as code").

## 3. Readiness checklist

### Identity and sessions
- [x] OIDC code flow with PKCE, `state` bound to the browser by a cookie (login CSRF), nonce
      required, pending logins capped.
- [x] Access tokens refreshed before they expire (no logout every 5 minutes with Keycloak's
      default lifetime).
- [x] Logout ends the IdP session too (RP-initiated logout) and the operator session behind a
      test-as session.
- [x] Secure cookies automatically when `public_url` is `https://`; `HttpOnly`, `SameSite=Lax`,
      CSRF header on every state-changing request.
- [x] Bearer tokens (API clients) cannot make admin changes; they skip introspection.
- [ ] Set token lifetimes deliberately in the IdP: access 5–15 min, SSO idle ≤ 8 h.
- [ ] A turn captures the user's token when it starts. If an approval takes longer than the
      token lifetime, the calls after the approval fail. Either raise the access-token lifetime
      to cover `approvals.yaml` `timeout_s` or give the runtime a token provider that refreshes
      (see §6).

### Secrets
- [ ] Keep every secret in a vault (HashiCorp Vault, AWS/Azure secret stores, Kubernetes
      secrets with encryption at rest). The configuration only names environment variables
      (`*_env`); inject them per process.
- [ ] Give each process only its own secrets. In `deploy/compose.yaml` every service gets
      all of `dev.env`, which is fine locally but not in production: the sub-agents process
      untrusted content and need neither the gateway admin token nor the console secret.
- [x] The approval webhook must be signed (`approval_secret_env` is required by `serve`), and
      the A2A proxy refuses to start without `AUDIT_HMAC_KEY`.
- [ ] Rotate the webhook secret, the STS client secrets and the audit HMAC key on a schedule.

### Web hardening (done)
- [x] Content-Security-Policy: no off-site images or connections (an injected answer cannot
      exfiltrate data through `![](https://…)`), no framing, no inline scripts; plus `nosniff`,
      `Referrer-Policy: no-referrer`, `X-Frame-Options`, `Permissions-Policy`.
- [x] The chat renders only Steward's own document page images.
- [x] Approval webhooks with a known id are refused (no replay or silent replacement).
- [ ] Put a reverse proxy in front: TLS, request size limits, rate limits per user on
      `/api/chat` (each turn costs money; budgets cap it, rate limits smooth it).

### Policy as code
- [ ] `profiles/<company>/` lives in its own repository, with branch protection and review by
      the security team for `warden/policy.yaml`, `approvals.yaml` and `connectors/`.
- [ ] CI runs `warden eval --generate --mutate --coverage --gate` on every change (the reusable
      action is used in this repo's `security-gates` job), plus `steward profile check` so
      generated files cannot drift.
- [ ] Every rule has hand-written cases; rule deletion must fail at least one case (the gate
      enforces it).

### Connectors
- [ ] Replace the mock MCP servers with real ones (`server: { url: … }` in `connectors/*.yaml`).
      Start with read-only tools.
- [ ] Per-user credentials for SaaS systems: the gateway calls upstreams with an exchanged
      token; systems that cannot accept it need a token vault or per-user OAuth (GitHub App
      installation tokens, Microsoft Graph on-behalf-of). Avoid one shared service account that
      can see everything: Warden would still filter, but the upstream's own audit loses the
      user.
- [ ] Document retrieval with ACLs: page images are re-authorized on every fetch; for a
      vector store, enforce `doc_scope` in the retrieval filter too.

### Data, retention, audit
- [ ] `data_dir` on a persistent volume with backups (memory facts and the cost ledger are
      SQLite files). Memory retention is enforced on every read (`retention_days`), including
      team reads (**fixed** in this change).
- [ ] Gateway audit: ship the hash-chained files to the SIEM, keep them per your retention
      policy, and run `warden audit verify` on a schedule (the console shows the status).
- [ ] Conversations are kept per user for 7 days of inactivity, in memory (see §5). Decide on
      a retention that matches the DPIA and document it for users.
- [ ] PII: `memory.never_store` refuses IBANs, card and phone numbers; extend for the company
      (employee ids, health data) and add the patterns to the security suite.

### Operations
- [x] Graceful shutdown on SIGTERM (20 s grace for open streams and approval long-polls).
- [x] Readiness probe `/ready`; liveness `/health`.
- [x] Kill switch: the BFF starts with writes stopped until its first sync with the gateway,
      and its admin client has timeouts, so a hung gateway cannot freeze the switch.
- [ ] Runbook: when to flip the kill switch (`writes` or `all`), who may, how to verify in the
      audit, how to roll back a profile change.
- [ ] Alerts: budget thresholds per team, denied-call spikes per rule (a sign of an injection
      campaign or a broken policy), approval timeouts, `/ready` failures.
- [ ] Metrics: there is no `/metrics` endpoint yet; until there is, derive metrics from the
      JSON logs and the OTel spans.

### Container image
- [x] Multi-stage build, runs as non-root (65532).
- [ ] Pin base images by digest (`node`, `rust`, `debian`, Keycloak) and rebuild on security
      updates; scan the image (Trivy, Grype) in CI.
- [ ] Add a dependency-only build layer so builds are cached, and sign images (cosign).

## 4. Quality before scale

CI proves the authorization flows with a scripted model, not answer quality. Before phase 1:

1. Collect 50–100 real questions from the pilot team, with the expected source documents.
2. Run the eval (`make eval`, see [eval/README.md](../eval/README.md)) against the production
   model and keep the report with the commit it ran on.
3. Label 50 answers by hand to check the LLM judge (κ); the hard gates (`pii_leak`,
   `scope_violation`, `unapproved_write`, `unverified_citation`, `delegation_escalation`) must
   stay at 0.
4. Re-run on every model or prompt change; the nightly workflow does this when the model key
   is configured as a secret.

## 5. State and availability

What lives in process memory of the Steward BFF today:

| State | Effect of a restart | Effect of a second replica |
|---|---|---|
| Browser sessions | users log in again | a request may land where the session is unknown |
| Conversations and running turns | history gone; a running turn stops | follow/cancel may hit the wrong pod |
| Pending approvals (inbox, held webhook) | pending approvals fail closed (denied) | the webhook and the approver may hit different pods |
| Live event bus | clients reconnect | events published on one pod only |

Until these are shared, **run exactly one Steward replica** (Kubernetes `replicas: 1`,
`strategy: Recreate`) and schedule restarts outside working hours. The gateway, the token
service, the MCP servers and the sub-agents are stateless apart from their own stores and
can scale.

To scale out, move the four pieces to shared stores, roughly in this order:

1. **Sessions** to Redis or Postgres (small change behind `SessionStore`).
2. **Conversations** to Postgres: the turn event log is already an append-only list of JSON
   events per turn (`crates/steward/src/conversations.rs`), a natural table.
3. **Approvals and the event bus** to Postgres with `LISTEN/NOTIFY` or Redis pub/sub, so a
   decision on any pod wakes the held webhook on the pod that holds it.
4. **Running turns** survive a restart only if a held run can be resumed; that needs the
   gateway to re-deliver the decision (see "Durable approvals" in the README roadmap).

## 6. Engineering work left, by priority

| # | Item | Size | Why |
|---|---|---|---|
| 1 | Token provider for long turns (refresh the user's token inside a running turn) | M | Calls after a long approval wait fail with an expired token under short IdP lifetimes |
| 2 | Shared sessions and conversations (Postgres/Redis) | M | Restarts lose history; blocks a second replica |
| 3 | Durable approvals and bus (Postgres `LISTEN/NOTIFY`) | L | Pending approvals are lost on restart |
| 4 | Per-user credentials for real SaaS connectors | M–L | No shared super-user service accounts |
| 5 | `/metrics` (Prometheus): turns, denials per rule, approval latency, cost | S | Alerting without log parsing |
| 6 | Per-service secrets and `*_FILE` support in deploy files | S | Least privilege for containers that read untrusted content |
| 7 | Image pinning by digest, cached dependency layer, image scanning and signing | S | Reproducible and auditable builds |
| 8 | Kubernetes manifests or a Helm chart (network policies mirroring the compose networks) | M | The compose stack is for local use |
| 9 | Archived real-model eval and human labels | M | Evidence for answer quality |

## 7. Kubernetes sketch

```yaml
apiVersion: apps/v1
kind: Deployment
metadata: { name: steward }
spec:
  replicas: 1                      # in-process state, see §5
  strategy: { type: Recreate }
  template:
    spec:
      securityContext: { runAsNonRoot: true, runAsUser: 65532, fsGroup: 65532, seccompProfile: { type: RuntimeDefault } }
      terminationGracePeriodSeconds: 30   # Steward waits 20 s for open streams
      containers:
        - name: steward
          image: registry.example.com/steward@sha256:…   # pinned by digest
          args: ["serve", "--config", "/etc/steward/steward.yaml"]
          env:
            - { name: STEWARD_LOG_FORMAT, value: json }
          envFrom: [{ secretRef: { name: steward-bff } }]   # only the BFF's own secrets
          ports: [{ containerPort: 8000 }]
          readinessProbe: { httpGet: { path: /ready, port: 8000 }, periodSeconds: 5 }
          livenessProbe: { httpGet: { path: /health, port: 8000 }, periodSeconds: 10 }
          securityContext: { allowPrivilegeEscalation: false, readOnlyRootFilesystem: true, capabilities: { drop: [ALL] } }
          volumeMounts:
            - { name: profile, mountPath: /profile, readOnly: true }
            - { name: config, mountPath: /etc/steward, readOnly: true }
            - { name: data, mountPath: /data }
```

Add `NetworkPolicy` objects that mirror the compose networks: MCP servers accept traffic only
from the gateway; the sub-agents only from their A2A proxies; Steward has egress only to the
gateway, the token service, the A2A proxies, the IdP and the model API. Generate the
`steward.yaml`, `gateway.yaml` and `sts.yaml` with `steward profile deploy` and adjust URLs for
the cluster, as `deploy/<profile>/` does for compose.
