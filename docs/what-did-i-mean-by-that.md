# What Did I Mean by “That”? Building Cross-App Context for AI Agents

[简体中文](./what-did-i-mean-by-that.zh-CN.md) · [Capy](../README.md)

After a long discussion in ChatGPT, we finally settle on an authorization policy.

> Give each client its own grant.

I switch to Codex. All I want to type is “Go ahead and implement that.”

To hand off the discussion myself, I have to scroll back through the conversation, cut the proposals we rejected, recover the constraints we kept, and check that the summary hasn't quietly turned “we considered it” into “we decided to do it.” I end up making some of the same decisions twice.

I built [Capy](../README.md) to skip that part. It keeps a local history of what was visible in permitted foreground windows on a Mac. Connected assistants can look up saved records through the Model Context Protocol (MCP). Even when the user gives them no search terms at all, they can call `resume_context({})`.

For one test, I gave that function three records. One contained the decision about client grants. Capy came back with an article about caching.

I pulled three fields out of the response. The last one bothered me most.

```json
{
  "status": "resolved",
  "recommended_session": 2,
  "requires_confirmation": false
}
```

**It picked the wrong record and told the assistant there was no need to ask.**

## How ten seconds of agreement lost to two minutes of reading

I could reproduce the failure through the actual MCP interface. I used synthetic records so I could vary the timing and amount of text independently. Here's the ten-second version of [test F11](../tests/recent_focus.rs).

| Record | Activity | Time in window | Visit ended | Non-whitespace characters | Old score |
|---|---|---:|---:|---:|---:|
| A · #1 | Discuss database design in ChatGPT | 5 min | 3 min ago | 1,500 | 4.20 |
| B · #2 | Read a browser article on caching | 2 min | 1 min ago | 1,000 | 4.82 |
| C · #3 | Confirm the grant policy in another ChatGPT conversation | 10 sec | Just now | 80 | 3.73 |

One version detail matters here. Capy v0.3.4 could pick up to two focal windows. By the time I got the response above, I'd already narrowed the development build to a single primary window to keep unrelated work out of the answer. It still used the old scoring rule.

```rust
let score = recency * 3.0 + dwell + density;
```

The first term rewards recent visits. The second grows logarithmically with time spent in the window. The third, despite the name `density`, counts non-whitespace characters. It awards one point per 400 characters, up to 1.5 points.

Compare B and C. Ending just now gave the decision a 0.75-point lead on recency. The article gained 1.30 points on text length alone. Add the time spent reading and the decision came in third.

I removed the article and tried again. Capy picked A.

That ruled out a tempting fix. I could filter out every technical article and the short confirmation would still lose to an earlier discussion. **The signals I used to estimate where someone spent their attention were poor guides to which decision they wanted to act on next.**

## Sometimes those ten seconds never made it to the ranker

The first test wrote start and end times directly into the database. Moving the test back one step, to capture, exposed another failure.

Imagine reading a one-line reply. You spend a few seconds thinking about it, then switch windows. Nothing on screen changes.

Capy skips unchanged frames to avoid repeating recognition and storage work. The session used to end at the time of the last content update. If the first frame was the only update, the database recorded a visit lasting zero seconds. Recent recall filters out visits shorter than three seconds to ignore accidental switches. No scoring change could rescue a record that never made the candidate list.

I separated two observations that the capture code had treated as one. When did the content change? When did we last verify that it was still visible? The [capture test](../tests/capture_policy.rs) drives the daemon's real logic with a simulated window provider.

| Time | Observation | What Capy does |
|---|---|---|
| 0 sec | The confirmation appears | Save the text |
| 3, 6, 10 sec | Same window, same content | Update the last verified time in memory |
| 13 sec | Codex is in front | Close the previous visit at 10 seconds |

Full, Balanced and Lite all recorded ten seconds in this simulation. The text appeared once. Static observations added no screenshots. The switch happened somewhere between seconds ten and thirteen, so I left those three seconds out. With just one observation, we still can't tell how long someone stayed.

## What can a switch to Codex tell us?

I used to discard records from the client asking the question. Otherwise, when Codex asked what I'd just been doing, it might find its own window containing that very question.

One detail about that window was worth keeping. **When did it appear?**

The [current implementation](../src/db/resume.rs) looks back 15 minutes by default and widens to 30 only if it finds no eligible records. When it recognizes the calling client, it can use the start time of that visit while excluding the client's text. I also changed how much each signal can contribute.

- Time spent and text length now contribute at most 0.8 and 0.5 points respectively to any candidate.
- If the latest eligible screen belongs to a recognized AI assistant, it gets up to 0.65 extra points.
- If the user then entered the calling client within 30 seconds, that screen gets up to another 0.5 points. Both bonuses decay with age.

Plug the original timestamps into the new formula and A scores 2.80, B scores 3.55, and C scores 4.38. There was no Codex record in that three-window example, so C got no points for a switch into the caller.

I ran `resume_context({})` again. This time `recommended_session` changed from 2 to **3**. The response contained the confirmation about grants. Neither the article nor the database discussion came along with it.

To isolate the effect of that signal, I wrote a [separate test with a terminal error](../tests/recent_focus.rs). I paired the same long article with a brief HTTP 413 failure. The article won. I added just one record showing that the user entered Codex immediately after the error. The terminal output moved into first place. The response still excluded the text from Codex.

These weights are engineering choices. Simply taking the last eligible window would also solve the opening example. I'd want to compare both approaches on independent cases before claiming that the extra machinery earns its keep across workflows.

## When should the assistant ask?

I changed C's duration from 14 seconds to 15. The answer changed again.

At 14 seconds, Capy returned C. At 15, both A and C qualified as sustained discussions. Capy returned `ambiguous` with candidate IDs, apps and timestamps. Neither discussion's text left the machine in that response. Giving the tool the specific topic of separate grants selected C directly.

A person's intent hardly changes on the fifteenth second. That boundary tells you something about the limits of the rule. Shorter visits can also compete when project identities disagree or conversations happen in quick succession. Even if a long article ranks first, Capy now checks for two plausible recent AI discussions further down the list.

There's a different problem inside a single conversation.

> Final decision. Give each client its own grant.
>
> Withdraw that decision. Hold off on implementation pending review.

Even if the second message was visible for just five seconds, I want Codex to see it first. Recent recall now keeps the latest eligible excerpt from the same AI conversation. Sometimes the latest excerpt includes a line like “Go with option two.” What was option two? When a conversation-specific URL and matching window metadata connect the two visits, Capy can include a `previous_session` ID for an earlier visit within the requested time range. The assistant can look up the earlier proposal if needed. The old draft stays out of the initial response.

I also replaced the confirmation in the test with an open question about separate grants, keeping the character count fixed. C still won. **A `resolved` result identifies a likely source. Whether to act depends on what the source says.**

## How I check for context pollution

Suppose a test fails in the store project. A sandbox project happens to have a file called `shipping.js` too, and its tests pass. One line of output from the sandbox could convince an assistant to declare the store fixed.

So I check the entire response. Did the failure make it through? Did the other project's result slip in? Even if the excerpt is clean, did a window title, URL or related snippet reveal a private conversation?

Across 20 fixed [targeted handoff cases](../tests/handoff_quality.rs), the tests found all 45 required pieces of evidence and detected none of the labeled unrelated or private material. When I removed document paths and had Capy infer project associations again, only 18 cases passed in full. One miss involved a note titled “Offline repro.” To see what forcing a match could cost, I added a second, similar note in a separate test. One said the upload failed after two reconnects. The other said three. The word “upload” alone gives me little reason to trust either one.

Those are retrieval results on synthetic data. The experiment I'd like to run next would give a coding assistant the same task twice, once with some unrelated prose and once with a passing test from the wrong project. How often would it declare victory too early? Counting the fraction of irrelevant tokens might miss the difference between those two distractions.

There's a privacy cost too. Capy encrypts saved history locally on the Mac. Screenshot sharing over MCP is off by default. Authorized clients can initiate queries and may forward the returned text to a model provider. Filtering automatic recall limits that particular response. Clients can still use other tools to search and read history.

I use `capy audit --details` to check which records were returned. The [privacy controls](./security-and-performance.md) let me pause AI queries with `capy privacy pause` or stop new capture with `capy stop`.

## Replay it on a Mac

These results come from a development checkout based on v0.3.4 (`56131cf`). From the root of a checkout containing the tests, run the following commands.

```sh
cargo test --locked --test recent_focus --test capture_policy --test handoff_quality -- --nocapture
cargo build --locked --bins
python3 tests/codex_handoff.py
```

The last command needs a Codex CLI with app-server support. The [script](../tests/codex_handoff.py) uses a temporary home directory, an isolated encrypted database and synthetic records. It calls MCP through a real Codex client and checks the audit log. It never reads your personal history.

In the [client test](./recall-validation.zh-CN.md), I added a private message and 30 seconds in Codex. The audit log showed one primary record, the confirmation about grants, and zero images. I added another recent discussion about encryption. Both conversations came back as candidate IDs. Neither body was included.

One question the script can’t answer is whether a model will decide to look anything up when all I type in a fresh conversation is “Continue.” The script made that decision for it.

If you regularly switch between assistants, I'd love a counterexample. The last time you said “Go ahead and do that,” how many windows back was the thing you meant? What did you open in between, and why?
