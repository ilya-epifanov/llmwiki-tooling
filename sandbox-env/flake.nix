{
  description = "Sandbox environment for coding agents in llmwiki-tooling";

  # DECISION: no other input. nixpkgs, llm-agents and every recipe come from agent-sandbox's own lock,
  # so llm-agents packages stay in cache.numtide.com.
  inputs.agent-sandbox.url = "git+file:///home/hajile/src/personal/agent-sandbox";

  outputs =
    { agent-sandbox, ... }:
    agent-sandbox.lib.mkSandboxFlake {
      module = {
        project = "llmwiki-tooling";
        use.rust = { };
      };
    };
}
