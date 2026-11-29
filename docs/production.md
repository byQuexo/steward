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
   Company IdP (Entra ID, Okta, Keycloak) ◄──OIDC──  Steward BFF + orchestrator   (1 replica, see §7)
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
- **Warden.** A separate project that Steward is pinned to. The gateway and the token service
  are Warden binaries; the company has to build, mirror and upgrade them (§4).
- **Documents.** The built-in document search is a demo over a sample file. A company needs
  its own retrieval pipeline; [docrag-bench](https://github.com/byQuexo/docrag-bench) is the
  example backend Steward is built for (§5).
- **Observability.** JSON logs (`STEWARD_LOG_FORMAT=json`, **done**), OpenTelemetry spans for
  every model call (`otlp_traces`), the gateway's audit files shipped to the SIEM, `/health`
  (liveness) and `/ready` (gateway reachable, **done**).

## 2. Rollout in phases

| Phase | Scope | Exit criteria |
|---|---|---|
| **0. Groundwork** | Security review and threat model sign-off ([threat-model.md](threat-model.md)); data protection impact assessment (DPIA); works council agreement where one exists (in Germany, a system that can monitor employees needs co-determination under § 87 (1) no. 6 BetrVG); model provider contract; IdP client and group mapping | Signed DPIA and works council agreement; pen test scheduled |
| **1. Read-only pilot** | One team, document Q&A with citations and read-only connectors; writes disabled by policy or with the kill switch at `writes` | Document pipeline (§5) for the team's sources; quality eval on the team's real questions (see §6); no unverified citations; users rate the answers |
| **2. Writes with approvals** | The same team; writes enabled, all with the user's own confirmation (`confirm_first`), large or risky ones with approvers or four eyes | Weeks without an unapproved write in the audit; approvers answer within the timeout |
| **3. Broader rollout** | More teams and connectors, one profile per business area or one shared profile | Durable state and HA (§7) done; on-call runbook; budget alerts |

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
      (see §8).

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
- [ ] Documents: a real retrieval backend instead of the sample corpus, with access rights
      synced from the source systems and enforced inside retrieval (§5).

### Warden
- [ ] Warden source mirrored inside the company; image builds do not depend on github.com (§4).
- [ ] One Warden commit everywhere: `Cargo.toml`, the Dockerfile's `WARDEN_REV` and the CI
      action. A named owner follows Warden's releases and security fixes.
- [ ] The `warden` CLI installed where the security suite and `warden audit verify` run.

### Data, retention, audit
- [ ] `data_dir` on a persistent volume with backups (memory facts and the cost ledger are
      SQLite files). Memory retention is enforced on every read (`retention_days`), including
      team reads (**fixed** in this change).
- [ ] Gateway audit: ship the hash-chained files to the SIEM, keep them per your retention
      policy, and run `warden audit verify` on a schedule (the console shows the status).
- [ ] Conversations are kept per user for 7 days of inactivity, in memory (see §7). Decide on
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

## 4. Warden: getting it and keeping it current

Warden ([byQuexo/warden](https://github.com/byQuexo/warden)) is a separate project, not part
of this repository. Steward uses it in three forms, all pinned to the same commit:

| Piece | What it does | Where Steward gets it today |
|---|---|---|
| Libraries (`warden-core`, `-identity`, `-audit`, `-gateway`, `-a2a`, `-rig`, `-eval`) | Policy engine, token handling, audit, the guard hook in the agent loop | Cargo git dependencies in [`Cargo.toml`](../Cargo.toml) |
| `warden-gateway` binary | The MCP gateway every tool call passes through | Built in the [`Dockerfile`](../Dockerfile) with `cargo install --git … --rev $WARDEN_REV` |
| `warden` CLI | Token service (`warden sts`), security suite (`warden eval`), audit check (`warden audit verify`) | The same Dockerfile step; in CI, Warden's reusable action (`uses: byQuexo/warden@<commit>`) |

To install the CLI on a workstation or a CI runner, use the commit from `Cargo.toml`:

```powershell
cargo install --locked --git https://github.com/byQuexo/warden --rev 65e1273aae37b20dad571efe8526ecbccc1cc912 warden-cli warden-gateway
```

Inside a company:

- **Mirror the source.** Copy the Warden repository to the company's Git server or artifact
  store so builds do not reach github.com. Point Cargo at the mirror (a `[patch]` section or a
  source replacement in `.cargo/config.toml`), and the Dockerfile's `WARDEN_REV` at the same
  commit. Check its licence with legal, as for any dependency.
- **One commit everywhere.** `Cargo.toml`, `WARDEN_REV` and the CI action must name the same
  commit: a gateway built from another commit can read a policy differently from the engine
  inside Steward.
- **Upgrades are pull requests.** Change all three pins together, run every profile's security
  suite, and have the security team review the change, like a policy change.
- **Name an owner** who follows Warden's releases and security fixes.

## 5. Documents and RAG

The `docs` connector answers questions from company documents with verified citations
(`docs.search`, `docs.list_documents`). Two backends sit behind the same tools
(`crates/steward-mcp-servers/src/docs.rs`):

- **Built-in (lexical).** BM25 keyword ranking over `profiles/<profile>/data/corpus.json`, a
  verbatim sentence as the quote, no model and no network. It runs the demo and the tests and
  is not meant for a company's documents.
- **[docrag-bench](https://github.com/byQuexo/docrag-bench)**, the example production backend.
  `steward-mcp --docrag <url>` (or `STEWARD_DOCRAG_URL`) switches the docs server to it, and
  `docrag_url` in `steward.yaml` lets the BFF fetch page images from it.

### What docrag-bench brings

- **Parsing per page:** Docling for digital PDFs and Office files, PaddleOCR-VL or Mistral OCR
  for scans. The page is the retrieval unit, and the page images are kept for display.
- **Hybrid retrieval in Qdrant:** BM25 as a sparse vector plus dense embeddings (bge-m3),
  fused with reciprocal rank fusion, optionally reranked (bge-reranker-v2-m3).
- **Verified answers:** every `[n]` marker must point to a citation whose quote appears in the
  page text; unsupported claims are flagged, and the service abstains when nothing supports an
  answer. Steward shows only these quotes, next to the page image.
- **An evaluation harness:** recall, MRR and nDCG with confidence intervals for every parser ×
  retriever combination, latency, and cost per 1,000 queries. Use it to pick the configuration
  on the company's own documents and questions, not on public benchmarks.
- **Cost reporting:** docrag's answer cost lands in Steward's cost ledger and counts against the
  budgets.

### The pipeline inside a company

1. **Sources.** Sync from SharePoint and OneDrive (Microsoft Graph), Confluence, file shares and
   ticket knowledge bases. Keep each document's source id, URL, last change and access list.
2. **Parse and index** with docrag-bench: a parser per document type, Qdrant on a persistent
   volume, the hybrid + rerank configuration that won the evaluation.
3. **Keep it current.** Re-index changed documents, delete documents deleted at the source, and
   sync access lists at least as often as content.
4. **Models under contract.** docrag calls its own answer model and runs its own embedding
   model; both fall under the same data processing terms as Steward's model. No free-tier APIs.
5. **Network.** docrag sits on the internal tools network; only the docs MCP server and the BFF
   (for page images) can reach it.

### Access control

A user's readable documents are the `doc_scope` attribute. It must be derived from the source
systems' access lists (group → documents), not maintained by hand. It is enforced at three
points:

1. **Warden** refuses a `docs.search` whose `doc_ids` are outside `doc_scope`, and re-authorizes
   every page image fetch (`/api/docs/pages/…`).
2. **The docs server** intersects the request with `doc_scope` again and drops every returned
   source outside it.
3. **Retrieval itself** must filter on the same scope (a Qdrant payload filter on the allowed
   documents or groups). Without it, text from documents the user may not read can still
   reach the answer model and shape the answer, even though their citations are removed.

### What is missing before docrag-bench can be connected

Steward's docrag client was written for a JSON `POST /query` taking `question` and `doc_ids`,
and page images at `/pages/{doc}/{page}.png`. docrag-bench's current API streams its answer as
server-sent events from `POST /query` (`query`, `lang`, `config`), serves page images at
`/pages/{doc}/{page}/image`, and has neither a document filter nor service authentication. One
of the two sides has to change:

- add a Steward-facing endpoint to docrag-bench (JSON, `doc_ids` mapped to a Qdrant payload
  filter, a service token or mTLS), **or**
- adapt the client in `docs.rs` to the streaming API and add the filter on docrag's side.

**Until retrieval filters by scope, connect only a corpus every pilot user may read in full.**

## 6. Quality before scale

CI proves the authorization flows with a scripted model, not answer quality. Before phase 1:

1. Collect 50–100 real questions from the pilot team, with the expected source documents.
2. Run the eval (`make eval`, see [eval/README.md](../eval/README.md)) against the production
   model and keep the report with the commit it ran on.
3. Label 50 answers by hand to check the LLM judge (κ); the hard gates (`pii_leak`,
   `scope_violation`, `unapproved_write`, `unverified_citation`, `delegation_escalation`) must
   stay at 0.
4. Re-run on every model or prompt change; the nightly workflow does this when the model key
   is configured as a secret.

## 7. State and availability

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

## 8. Engineering work left, by priority

| # | Item | Size | Why |
|---|---|---|---|
| 1 | Token provider for long turns (refresh the user's token inside a running turn) | M | Calls after a long approval wait fail with an expired token under short IdP lifetimes |
| 2 | docrag-bench connection: matching API, `doc_ids` as a retrieval filter, service auth (§5) | M | The pilot is document Q&A; the built-in search is a demo |
| 3 | Access-list sync from the document sources into `doc_scope` and the index | M | Users must see exactly what they may read at the source |
| 4 | Shared sessions and conversations (Postgres/Redis) | M | Restarts lose history; blocks a second replica |
| 5 | Durable approvals and bus (Postgres `LISTEN/NOTIFY`) | L | Pending approvals are lost on restart |
| 6 | Per-user credentials for real SaaS connectors | M–L | No shared super-user service accounts |
| 7 | Warden mirror and single pin (§4) | S | Builds must not depend on github.com |
| 8 | `/metrics` (Prometheus): turns, denials per rule, approval latency, cost | S | Alerting without log parsing |
| 9 | Per-service secrets and `*_FILE` support in deploy files | S | Least privilege for containers that read untrusted content |
| 10 | Image pinning by digest, cached dependency layer, image scanning and signing | S | Reproducible and auditable builds |
| 11 | Kubernetes manifests or a Helm chart (network policies mirroring the compose networks) | M | The compose stack is for local use |
| 12 | Archived real-model eval and human labels | M | Evidence for answer quality |

## 9. Kubernetes sketch

```yaml
apiVersion: apps/v1
kind: Deployment
metadata: { name: steward }
spec:
  replicas: 1                      # in-process state, see §7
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
