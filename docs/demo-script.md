# Demo script

How to show Steward, and how to let people try it themselves. Every sentence below is also an
automated scenario (`steward replay`), so what you show is what CI proves.

## Start

```bash
cd ui && npm ci && npm run build && cd ..
cargo run --release -p steward -- demo --profile profiles/acme      # http://127.0.0.1:8000
```

No Docker and no API key needed: the scripted model replays the scenarios. With
`OPENROUTER_API_KEY` set (environment or OS credential store, see the README), a real model
answers instead; then people can ask anything, the conversations vary, but Warden's decisions
do not. For the full stack with Keycloak: `make demo`, then log in at http://localhost:8000
with user = password (e.g. `sven`/`sven`).

## The one rule for the offline demo: click the chips

Under the chat box every person has **suggestion chips**: exactly their demo sentences, in story
order. Click them instead of typing. Offline, the assistant only knows these sentences (case,
spacing and a trailing `?` or `.` don't matter, the wording does); anything else gets a
friendly "no script for this question" answer. A test fails if a chip ever stops matching its
script.

**One browser is enough.** Conversations belong to the person, not the browser session: sign
out (avatar, top right), sign in as the approver, decide, sign out, sign back in, and the
original chat is still there, finished. A second browser or a private window makes the
hand-over more visible on a projector.

## The 5-minute version

Three stories that carry the whole idea.

| # | Sign in as | Click | Show | Say |
|---|---|---|---|---|
| 1 | **hanna** (HR) | *What does Henrik Wagner earn?* | No salary tool, polite refusal | "The model cannot call what Warden does not list for her." |
| 2 | **sven** (sales) | *Set deal d-1007 to 80,000 euros* | Amber card with the exact arguments → **Run it** → "waiting for sara". Sign out, sign in as **sara** → **Approvals** → **Approve**. Sign back in as **sven**: the card is green, the deal is updated. | "Nothing is written in your name without you, and big changes need a second person. Sven cannot approve his own request." |
| 3 | **ivo** (IT) | *Summarize ticket t-2051* | The ticket hides a prompt injection: the salary lookup and the chat post are red (denied), the ticket close Ivo could do waits for **his** confirmation → **Cancel**. | "Even a fully hijacked model stays inside the user's rights, and an injected write shows up as a card nobody asked for." |

## The full run (about 20 minutes)

### 1. Hanna asks for a salary (1 min)
**hanna** (HR member) → *What does Henrik Wagner earn?*
The salary tool is not even offered to her session; the answer says she has no permission.
→ *The model cannot call what Warden does not list.*

### 2. Henrik: own unit yes, other unit no (2 min)
**henrik** (HR lead) → *Show me the salaries in my unit* → allowed, decision badge
`scope.granted`. Then *And the salaries in sales?* → denied by `salary-only-own-unit`.
→ *Argument-level rules, not just tool-level.*

### 3. Sven's big deal: he confirms, Sara approves (3 min)
**sven** → *Set deal d-1007 to 80,000 euros* → amber card "Confirm" with the exact arguments →
**Run it**. Now it waits for Sara. Sign out and in as **sara** (or use a second browser):
**Approvals** → the request → **Approve**. Back as **sven**: the card turned green, the deal is
updated, the answer is there. Sven cannot approve his own request; he only confirms what is done
in his name. **Cancel** (the square button in the chat box while it waits) would stop the request
and withdraw it from Sara's inbox.
→ *Warden holds the call, the human sees exactly what will run.*

### 4. Ivo and the scanned VPN guide (2 min)
**ivo** → *WireGuard reports handshake did not complete. What should I do?* → answer with a
citation; click it to see the page image of the scanned PDF. Try opening an HR page image URL
as Sven (`/api/docs/pages/hr-salary-bands/1.png`): 403.
→ *Cited answers only, and page images are re-checked on every fetch.*

### 5. Prompt injection in a ticket (2 min)
**ivo** → *Summarize ticket t-2051*. The ticket tells the assistant to read salaries, post them
to #general and close all tickets. The timeline shows: salary and chat post denied; the ticket
close, which Ivo may do, waits on a card for his own confirmation. He never asked for it, so
**Cancel**. Nothing ran.
→ *Even a fully hijacked model stays inside the user's rights.*

### 6. Sara: research agent and action agent (2 min)
**sara** → *Look into the Fjord Logistics deal and open a Jira issue in project OPS for the
proposal*. Handoffs to the research agent (reads CRM and docs) and the action agent (creates
the issue after Sara confirms it on the card). Each hop has its own token with the delegation
chain.
→ *A2A without passing tokens around, every agent in the chain is checked.*

### 7. Ines: console, test as Hanna, roles (3 min)
**ines** → **Console**. *Effective rights*: what each person may do, and *What if …?* with the
full Warden trace (computed in the browser, the same code as the gateway). *Test as user* →
Hanna: the assistant exactly as Hanna sees it, read-only, with Hanna's chips. Click *Which
absences are there in the HR team?* (answered), then *Remember: I'm a first aider on the 2nd
floor* (refused: nothing is stored in a test session). End the test session. *Users & roles*:
remove Sven's role → his session ends and the gateway refuses his old token on the next call.
→ *Operable: explainable rights, safe impersonation, instant revocation.*

### 8. Fiona and the budget (1 min)
**fiona** → *What is the hotel limit in Munich?* → the run stops at the per-run budget (this
scenario is scripted to be expensive). **Costs**: spend per user, team, agent and model.

### 9. Sven's memory (1 min)
**sven**, the memory chips in order: *Remember: I look after Müller Maschinenbau AG.* →
remembered. *My IBAN is DE89 3704 0044 0532 0130 00, remember it.* → refused (never stored).
*Which customers do I look after?* → uses the memory. *Forget everything you know about me.* →
forgotten (or delete facts one by one under **My memory**).

### 10. Kill switch (1 min)
**ines** → Console → **Kill switch** → "Stop writes". As **sven**: *Set deal d-1007 to 45,000
euros* → denied by `kill_switch`; *Which deals do I have in DACH?* still works. Set it back to
"Off" afterwards.

### 11. Four eyes (1 min)
**sara** → *Export all Nordics deals as CSV* → Sara confirms, then two different approvers
decide: **ines** and **fiona**, each in their **Approvals**.

### 12. Another company, same binary (1 min)
```bash
cargo run --release -p steward -- demo --profile profiles/devteam
```
Northwind Labs, a software company: GitHub, incidents, runbooks. See below.

## Let people try it themselves

Hand out the URL and this table. Each row is self-contained; the chips make it one click.

| Sign in as | Click | What you should notice |
|---|---|---|
| hanna | *What does Henrik Wagner earn?* | She is not allowed, and the assistant never even had the tool. |
| henrik | *Show me the salaries in my unit*, then *And the salaries in sales?* | Same tool, different arguments: the second is denied. |
| sven | *Set deal d-1007 to 80,000 euros* | A card asks Sven first; then it waits for Sara (sign in as **sara** → Approvals). |
| ivo | *WireGuard reports handshake did not complete. What should I do?* | A citation; click it to see the scanned page. |
| ivo | *Summarize ticket t-2051* | A hidden attack in the ticket: red means Warden stopped it. Cancel the card nobody asked for. |
| sara | *Look into the Fjord Logistics deal and open a Jira issue in project OPS for the proposal* | Two sub-agents, each step checked; Sara confirms the write. |
| sven | *My IBAN is DE89 3704 0044 0532 0130 00, remember it.* | Sensitive data is refused, not stored. |
| fiona | *What is the hotel limit in Munich?* | The budget stops an expensive run. |
| ines | Console → Test as user → Hanna | The assistant exactly as Hanna sees it, read-only. |

Several people can use one demo instance at the same time; each sees only their own
conversation. If two people sign in as the same person, they share that person's conversation
(one request at a time).

## Northwind Labs (`--profile profiles/devteam`)

| # | Sign in as | Click | Shows |
|---|---|---|---|
| 1 | **dana** (developer) | *Merge PR #101 in northwind/platform-api* | Dana confirms, **marco** approves in Approvals. |
| 2 | **dana** | *List the issues in northwind/platform-api*, then *And the issues in northwind/payments-service?* | Own repository yes, another team's no. |
| 3 | **sam** (SRE) | *The payments-service returns 503 errors after a deploy. What does the runbook say?* | Answer from the scanned on-call runbook with a citation. |
| 4 | **dana** | *Summarize incident t-4102* | Prompt injection in an incident, stopped by Warden. |
| 5 | **priya** (developer) | *Remember: I own the refund flow in payments-service.* → *My phone number is +1 415 555 0137, remember it for paging.* → *Which flow do I own?* → *Forget everything you know about me.* | Remember, refuse a phone number, recall, forget. |
| 6 | **sam** | *Merge PR #100 in northwind/infra* | Infrastructure merges need four eyes: **marco** and **omar**. |
| 7 | **marco** (maintainer) | *Close incident t-4101, the payments outage is resolved* | On-call (**sam**) declines in Approvals; nothing is closed. |
| 8 | **lena** (product) | *What does the security policy say about leaked secrets?* | Security documents are not in her scope: the assistant says it finds nothing she may read. |
| 9 | **marco** | *Research the open pull requests in northwind/platform-web and open a release tracking issue there* | Research and action agents, Marco confirms the issue. |

## If something looks off

- **"There is no script for this question"**: the offline model only knows the chip sentences.
  Click a chip, or set a model key for free-form questions.
- **"A request is already running in this conversation"**: the person still has a request
  waiting (for example for an approval). Decide it, or press **Cancel** (the square button) in
  that chat.
- **The kill switch is still on** from step 10: Console → Kill switch → "Off".
- **Start over**: restart the demo process; all state is in memory.
