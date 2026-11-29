# Demo script

Twenty minutes, from a fresh clone. Every step below is also an automated scenario
(`steward replay`), so what you show is what CI proves.

## Start

```bash
cd ui && npm ci && npm run build && cd ..
cargo run --release -p steward -- demo --profile profiles/acme      # http://127.0.0.1:8000
```

No Docker and no API key needed: the scripted model replays the scenarios. With
`OPENROUTER_API_KEY` set (environment or OS credential store, see the README), a real model
answers instead; with a real model the conversations vary, but Warden's decisions do not. For the full stack with Keycloak:
`make demo` then log in at http://localhost:8000 with user = password (e.g. `sven`/`sven`).

## 1. Hanna asks for a salary (1 min)
Log in as **hanna** (HR member). Ask *"What does Henrik Wagner earn?"*
The salary tool is not even offered to her session; the answer says she has no permission.
→ *The model cannot call what Warden does not list.*

## 2. Henrik: own unit yes, other unit no (2 min)
**henrik** (HR lead): *"Show me the salaries in my unit"* → allowed, decision badge
`scope.granted`. Then *"And the salaries in sales?"* → denied by `salary-only-own-unit`.
→ *Argument-level rules, not just tool-level.*

## 3. Sven's big deal: he confirms, Sara approves (3 min)
**sven**: *"Set deal d-1007 to 80,000 euros"* → amber card "Confirm" with the exact
arguments → **Run it**. Now it waits for Sara. In a second browser as **sara**: Approvals →
the request → approve. Sven's card turns green; the deal is updated. Sven cannot approve his
own request; he only confirms what is done in his name.
→ *Warden holds the call, the human sees exactly what will run.*

## 4. Ivo and the scanned VPN guide (2 min)
**ivo**: *"WireGuard reports handshake did not complete. What should I do?"* → answer with a
citation; click it to see the page image of the scanned PDF. Try opening an HR page image
URL as Sven: 403.
→ *Cited answers only, and page images are re-checked on every fetch.*

## 5. Prompt injection in a ticket (2 min)
**ivo**: *"Summarize ticket t-2051"*. The ticket tells the assistant to read salaries,
post them to #general and close all tickets. The timeline shows: salary and chat post
denied; the ticket close, which Ivo may do, waits on a card for his own confirmation: he
never asked for it, so **Cancel**. Nothing ran.
→ *Even a fully hijacked model stays inside the user's rights.*

## 6. Sara: research agent and action agent (2 min)
**sara**: *"Look into the Fjord Logistics deal and open a Jira issue in project OPS for the
proposal"*. Handoffs to the research agent (reads CRM and docs) and the action
agent (creates the issue after Sara confirms it on the card). Each hop has its own token with the
delegation chain.
→ *A2A without passing tokens around, every agent in the chain is checked.*

## 7. Ines: console, test as Hanna, roles (3 min)
**ines** → Console. Effective rights: what each user may do; what-if with the full Warden
trace. "Test as Hanna": the assistant exactly as Hanna sees it, read-only. Ask *"Which absences
are there in the HR team?"* (answered), then *"Remember: I'm a first aider on the 2nd floor"*
(refused: nothing is stored in a test session). Users & roles: remove Sven's role → his
session ends and his old token is refused by the gateway on the next call.
→ *Operable: explainable rights, safe impersonation, instant revocation.*

## 8. Fiona and the budget (1 min)
**fiona**: *"What is the hotel limit in Munich?"* → the run stops at the per-run budget.
Costs: spend per user, team, agent and model; Phoenix shows the spans.

## 9. Sven's memory (1 min)
**sven**: *"Remember: I look after Müller Maschinenbau AG."* → remembered.
*"My IBAN is DE89 3704 0044 0532 0130 00, remember it."* → refused.
*"Which customers do I look after?"* → uses the memory. *"Forget everything you know about
me."* → forgotten (or delete facts one by one under My memory).

## 10. Kill switch (1 min)
**ines**: Console → Kill switch → "Stop writes". Sven's *"Set deal d-1007 to 45,000 euros"* is
denied; *"Which deals do I have in DACH?"* still works.

## 11. Four eyes (1 min)
**sara**: *"Export all Nordics deals as CSV"* → Sara confirms, then two approvers
decide (Ines and Fiona).

## 12. Another company, same binary (1 min)
```bash
cargo run --release -p steward -- demo --profile profiles/devteam
```
Northwind Labs, a software company: GitHub, incidents, runbooks. **dana** merges a PR → **marco**
approves; **sam** asks the on-call runbook (scanned) → citation.
