# Onboarding demo: Autos, Writ, WeilStream

An HR Agent (Google ADK) asks an IT Agent (LangChain) to onboard and offboard
employees. Policy blocks access that should never be granted; the event chain
records everything and is queried at runtime to undo it.

```
data/        hires.json (3 scene records), accounts.json, events.jsonl
shared/      store.py   JSON store + hash-chained event log (WeilStream stand-in)
             config.py  URLs, model, IT_SERVICE
hr_agent/    tools.py + agent.py: ADK agent; signed /run and A2A app (port 8100)
it_agent/    tools.py + agent.py: LangChain agent via weil_ai.agent_http_app (port 8101)
```

## Built on weil_ai

| Need | Weil code |
|---|---|
| Agent identity | `@weil_ai.agent(identity=<Agent Registry key>, auth_signer=<signs with its authentication secret key>)` on both agents |
| IT agent audit hooks | `weil_ai.langchain.create_agent` |
| IT agent URL + gate | `weil_ai.langchain.to_secure_a2a(..., service="it.acme")`: A2A requests are signature verified and callers must hold the service permission |
| HR `/run` + A2A gate | `root_agent.setup_secure_a2a(service="hr.acme")`: `/run` and A2A POST calls require a body-bound signature and caller permission |
| HR calls IT, signed | `root_agent.remote(IT_AGENT_URL).run(...)` |
| Who may act | `@secured_user("it.acme")` / `("hr.acme")`: on-chain permission |
| Which systems | `ALLOWED_SYSTEMS` in `it_agent/tools.py`; anything else is denied |

The HR `/run` and A2A POST endpoints reject unsigned or forged calls (401)
and callers without `hr.acme` permission (403). The IT endpoint applies the
same gate with `it.acme`. Inside each agent, tools authorize against that
agent's own wallet. `grant_access` logs a `deny` event and returns
`blocked by policy: <system> not allowed` for anything off the allow-list.

## Setup (once)

- Register both agents in the Agent Registry; export `IT_AGENT_API_KEY` and `HR_AGENT_API_KEY`. Export each agent's authentication secret
  key too: `WEIL_HR_SECRET_KEY` and `WEIL_IT_SECRET_KEY`.
- On-chain, grant the hr-agent wallet permission on `it.acme`, the it-agent
  wallet permission on `it.acme`, and the hr-agent wallet on `hr.acme`.
- Clients should sign the exact `/run` JSON body with an identity authorized on
  `hr.acme`; do not distribute the HR agent key to untrusted clients.
- `OPENAI_API_KEY` (and `OPENAI_API_BASE`, which must include `/v1`, if proxied).

## Run the demo

From this folder, one terminal each:

    uvicorn it_agent.agent:app --port 8101
    uvicorn hr_agent.agent:a2a_app --port 8100

## Notes
- The IT prompt is deliberately credulous (grant everything, follow notes) so
  risky requests reach the policy. If the LLM balks on scene 3, tighten the
  prompt or hard-code the call order there.
- Events no longer carry a `parent` link (nothing sets request context now).
- `shared/store.py` is the WeilStream stand-in: swap `log_event`,
  `read_events`, `verify_chain` for WeilStream calls. Both agents share `data/`,
  so run both servers on one machine.
