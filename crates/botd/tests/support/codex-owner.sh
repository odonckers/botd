#!/bin/sh
set -eu
test ! -e ./private-project-marker
read -r hello
case "$hello" in *'"initialize"'*) ;; *) exit 1 ;; esac
echo '{"id":1,"result":{"userAgent":"botd/0.179.0"}}'
read -r initialized
case "$initialized" in *'"initialized"'*) ;; *) exit 1 ;; esac
read -r account
case "$account" in
  *'"account/read"'*'"refreshToken":false'*) ;;
  *) exit 1 ;;
esac
echo '{"id":2,"result":{"requiresOpenaiAuth":true,"account":{"type":"chatgpt"}}}'
read -r settings
case "$settings" in *'"config/read"'*'"includeLayers":false'*) ;; *) exit 1 ;; esac
echo '{"id":3,"result":{"config":{"features":{"shell_tool":false,"multi_agent":false,"multi_agent_v2":false,"unified_exec":false,"apps":false,"plugins":false,"hooks":false,"computer_use":false,"skill_mcp_dependency_install":false,"remote_plugin":false,"code_mode":false,"code_mode_host":false,"external_agent_memory_import":false},"model_provider":"openai","web_search":"disabled","analytics":{"enabled":false},"mcp_servers":{},"model_providers":{},"openai_base_url":null,"notify":null}}}'
read -r thread
case "$thread" in
  *baseInstructions*|*dynamicTools*) exit 1 ;;
  *developerInstructions*"You run as a plain session"*) ;;
  *) exit 1 ;;
esac
for required in '"thread/start"' '"model":"gpt-5.4"' '"ephemeral":true' '"modelProvider":"openai"' '"environments":[]' '"selectedCapabilityRoots":[]'; do
  case "$thread" in *"$required"*) ;; *) exit 1 ;; esac
done
printf '{"id":4,"result":{"model":"gpt-5.4","modelProvider":"openai","cwd":"%s","thread":{"id":"thread-a","ephemeral":true,"modelProvider":"openai","cwd":"%s","environments":[]},"sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}}\n' "$PWD" "$PWD"
read -r turn
case "$turn" in
  *'"turn/start"'*'First local question'*)
    echo '{"id":5,"result":{"turn":{"id":"turn-a","status":"inProgress"}}}'
    echo '{"method":"item/agentMessage/delta","params":{"threadId":"thread-a","turnId":"turn-a","itemId":"one","delta":"First reply"}}'
    echo '{"method":"item/completed","params":{"threadId":"thread-a","turnId":"turn-a","item":{"type":"agentMessage","id":"one","text":"First reply"}}}'
    echo '{"method":"turn/completed","params":{"threadId":"thread-a","turn":{"id":"turn-a","status":"completed"}}}'
    read -r second
    case "$second" in *'"turn/start"'*'Second local question'*) ;; *) exit 1 ;; esac
    echo '{"id":6,"result":{"turn":{"id":"turn-b","status":"inProgress"}}}'
    echo '{"method":"item/agentMessage/delta","params":{"threadId":"thread-a","turnId":"turn-b","itemId":"two","delta":"Second reply"}}'
    echo '{"method":"item/completed","params":{"threadId":"thread-a","turnId":"turn-b","item":{"type":"agentMessage","id":"two","text":"Second reply"}}}'
    echo '{"method":"turn/completed","params":{"threadId":"thread-a","turn":{"id":"turn-b","status":"completed"}}}'
    read -r _
    exit 0 ;;
esac
case "$turn" in *'"turn/start"'*'BOTD_SMOKE_OK'*) ;; *) exit 1 ;; esac
echo '{"id":5,"result":{"turn":{"id":"turn-a","status":"inProgress"}}}'
echo '{"method":"item/agentMessage/delta","params":{"threadId":"thread-a","turnId":"turn-a","itemId":"item","delta":"BOTD_"}}'
echo '{"method":"item/agentMessage/delta","params":{"threadId":"thread-a","turnId":"turn-a","itemId":"item","delta":"SMOKE_OK"}}'
echo '{"method":"item/completed","params":{"threadId":"thread-a","turnId":"turn-a","item":{"type":"agentMessage","id":"item","text":"BOTD_SMOKE_OK"}}}'
echo '{"method":"turn/completed","params":{"threadId":"thread-a","turn":{"id":"turn-a","status":"completed"}}}'
read -r _
