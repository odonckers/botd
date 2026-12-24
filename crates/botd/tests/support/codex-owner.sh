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
if test -f "$CODEX_HOME/simulate-signed-out"; then
  echo '{"id":2,"result":{"requiresOpenaiAuth":true,"account":null}}'
  read -r _eof || exit 0
  exit 1
fi
echo '{"id":2,"result":{"requiresOpenaiAuth":true,"account":{"type":"chatgpt"}}}'
read -r settings
case "$settings" in *'"config/read"'*'"includeLayers":false'*) ;; *) exit 1 ;; esac
echo '{"id":3,"result":{"config":{"features":{"shell_tool":false,"view_image":false,"goals":false,"image_generation":false,"multi_agent":false,"multi_agent_v2":false,"unified_exec":false,"apps":false,"plugins":false,"hooks":false,"computer_use":false,"skill_mcp_dependency_install":false,"remote_plugin":false,"code_mode":false,"code_mode_host":false,"external_agent_memory_import":false},"model_provider":"openai","web_search":"disabled","analytics":{"enabled":false},"mcp_servers":{},"model_providers":{},"openai_base_url":null,"notify":null}}}'
read -r thread
case "$thread" in
  *'"name":"botd_check"'*)
    case "$thread" in *'"name":"botd_create"'*) exit 1 ;; esac
    case "$thread" in *'"name":"botd_edit"'*) ;; *) exit 1 ;; esac
    for required in '"thread/start"' '"model":"gpt-5.4"' '"ephemeral":true' '"modelProvider":"openai"' '"environments":[]' '"selectedCapabilityRoots":[]' '"name":"botd_read"' '"sandbox":"read-only"' '"approvalPolicy":"untrusted"'; do
      case "$thread" in *"$required"*) ;; *) exit 1 ;; esac
    done
    printf '{"id":4,"result":{"model":"gpt-5.4","modelProvider":"openai","cwd":"%s","thread":{"id":"edit","ephemeral":true,"modelProvider":"openai","cwd":"%s","environments":[]},"sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}}\n' "$PWD" "$PWD"
    read -r turn
    case "$turn" in *'"turn/start"'*'"environments":[]'*'Check source'*) ;; *) exit 1 ;; esac
    echo '{"id":5,"result":{"turn":{"id":"add","status":"inProgress"}}}'
    for n in 1 2 3; do
      tool=botd_check
      args='{"path":"src/test.sh"}'
      printf '{"id":%d,"method":"item/tool/call","params":{"supportedResultFormat":"structuredContent","threadId":"edit","turnId":"add","callId":"edit%d","namespace":null,"tool":"%s","arguments":%s}}\n' "$n" "$n" "$tool" "$args"
      read -r answer
      case "$n:$answer" in
        1:*'"text":"denied"'*'"success":false'*) ok=false ;;
        2:*'"text":"syntax OK"'*'"success":true'*) ok=true ;;
        3:*'"text":"check failed"'*'"success":false'*) ok=false ;;
        *) exit 1 ;;
      esac
      printf '{"method":"item/completed","params":{"threadId":"edit","turnId":"add","item":{"type":"dynamicToolCall","id":"edit%d","tool":"%s","arguments":%s,"success":%s,"contentItems":[]}}}\n' "$n" "$tool" "$args" "$ok"
    done
    echo '{"method":"item/completed","params":{"threadId":"edit","turnId":"add","item":{"type":"agentMessage","id":"reply","text":"Check complete"}}}'
    echo '{"method":"turn/completed","params":{"threadId":"edit","turn":{"id":"add","status":"completed"}}}'
    read -r _eof || exit 0
    exit 1 ;;
  *'"name":"botd_edit"'*)
    case "$thread" in *'"name":"botd_create"'*) exit 1 ;; esac
    for required in '"thread/start"' '"model":"gpt-5.4"' '"ephemeral":true' '"modelProvider":"openai"' '"environments":[]' '"selectedCapabilityRoots":[]' '"name":"botd_read"' '"sandbox":"read-only"' '"approvalPolicy":"untrusted"'; do
      case "$thread" in *"$required"*) ;; *) exit 1 ;; esac
    done
    printf '{"id":4,"result":{"model":"gpt-5.4","modelProvider":"openai","cwd":"%s","thread":{"id":"edit","ephemeral":true,"modelProvider":"openai","cwd":"%s","environments":[]},"sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}}\n' "$PWD" "$PWD"
    read -r turn
    case "$turn" in *'"turn/start"'*'"environments":[]'*'Edit source'*) ;; *) exit 1 ;; esac
    echo '{"id":5,"result":{"turn":{"id":"add","status":"inProgress"}}}'
    for n in 1 2 3 4 5 6; do
      tool=botd_read
      args='{"path":"src/lib.rs"}'
      case "$n" in
        2|4) tool=botd_edit; args='{"path":"src/lib.rs","content":"replacement\n"}' ;;
        6) tool=botd_edit; args='{"path":"src/lib.rs","content":"later"}' ;;
      esac
      printf '{"id":%d,"method":"item/tool/call","params":{"supportedResultFormat":"structuredContent","threadId":"edit","turnId":"add","callId":"edit%d","namespace":null,"tool":"%s","arguments":%s}}\n' "$n" "$n" "$tool" "$args"
      read -r answer
      case "$n:$answer" in
        [13]:*'"text":"approved source"'*'"success":true'*) ok=true ;;
        2:*'"text":"denied"'*'"success":false'*) ok=false ;;
        4:*'"text":"edited"'*'"success":true'*) ok=true ;;
        5:*'"text":"replacement\n"'*'"success":true'*) ok=true ;;
        6:*'"text":"edit failed"'*'"success":false'*) ok=false ;;
        *) exit 1 ;;
      esac
      printf '{"method":"item/completed","params":{"threadId":"edit","turnId":"add","item":{"type":"dynamicToolCall","id":"edit%d","tool":"%s","arguments":%s,"success":%s,"contentItems":[]}}}\n' "$n" "$tool" "$args" "$ok"
    done
    echo '{"method":"item/completed","params":{"threadId":"edit","turnId":"add","item":{"type":"agentMessage","id":"reply","text":"Edit complete"}}}'
    echo '{"method":"turn/completed","params":{"threadId":"edit","turn":{"id":"add","status":"completed"}}}'
    read -r _eof || exit 0
    exit 1 ;;
  *'"name":"botd_create"'*)
    for required in '"thread/start"' '"model":"gpt-5.4"' '"ephemeral":true' '"modelProvider":"openai"' '"environments":[]' '"selectedCapabilityRoots":[]' '"name":"botd_read"' '"sandbox":"read-only"' '"approvalPolicy":"untrusted"'; do
      case "$thread" in *"$required"*) ;; *) exit 1 ;; esac
    done
    printf '{"id":4,"result":{"model":"gpt-5.4","modelProvider":"openai","cwd":"%s","thread":{"id":"create","ephemeral":true,"modelProvider":"openai","cwd":"%s","environments":[]},"sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}}\n' "$PWD" "$PWD"
    read -r turn
    case "$turn" in *'"turn/start"'*'"environments":[]'*'Create source'*) ;; *) exit 1 ;; esac
    echo '{"id":5,"result":{"turn":{"id":"add","status":"inProgress"}}}'
    for n in 1 2 3; do
      case "$n" in 1|2) file=hello.rs ;; 3) file=occupied.rs ;; esac
      args=$(printf '{"path":"%s","content":"fn main() {}\\n"}' "$file")
      printf '{"id":%d,"method":"item/tool/call","params":{"supportedResultFormat":"structuredContent","threadId":"create","turnId":"add","callId":"create%d","namespace":null,"tool":"botd_create","arguments":%s}}\n' "$n" "$n" "$args"
      read -r answer
      case "$n:$answer" in
        1:*'"id":1'*'"text":"denied"'*'"success":false'*) ok=false ;;
        2:*'"id":2'*'"text":"created"'*'"success":true'*) ok=true ;;
        3:*'"id":3'*'"text":"create failed"'*'"success":false'*) ok=false ;;
        *) exit 1 ;;
      esac
      printf '{"method":"item/completed","params":{"threadId":"create","turnId":"add","item":{"type":"dynamicToolCall","id":"create%d","tool":"botd_create","arguments":%s,"success":%s,"contentItems":[]}}}\n' "$n" "$args" "$ok"
    done
    echo '{"method":"item/completed","params":{"threadId":"create","turnId":"add","item":{"type":"agentMessage","id":"reply","text":"Creation complete"}}}'
    echo '{"method":"turn/completed","params":{"threadId":"create","turn":{"id":"add","status":"completed"}}}'
    read -r _eof || exit 0
    exit 1 ;;
  *'"dynamicTools":'*)
    for required in '"thread/start"' '"model":"gpt-5.4"' '"ephemeral":true' '"modelProvider":"openai"' '"environments":[]' '"selectedCapabilityRoots":[]' '"name":"botd_read"' '"sandbox":"read-only"' '"approvalPolicy":"untrusted"'; do
      case "$thread" in *"$required"*) ;; *) exit 1 ;; esac
    done
    case "$thread" in *baseInstructions*|*private-project-marker*) exit 1 ;; esac
    printf '{"id":4,"result":{"model":"gpt-5.4","modelProvider":"openai","cwd":"%s","thread":{"id":"review","ephemeral":true,"modelProvider":"openai","cwd":"%s","environments":[]},"sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}}\n' "$PWD" "$PWD"
    read -r turn
    case "$turn" in *'"turn/start"'*'"environments":[]'*'Review source'*) ;; *) exit 1 ;; esac
    echo '{"id":5,"result":{"turn":{"id":"rev","status":"inProgress"}}}'
    for n in 1 2 3; do
      printf '{"id":%d,"method":"item/tool/call","params":{"supportedResultFormat":"structuredContent","threadId":"review","turnId":"rev","callId":"read%d","namespace":null,"tool":"botd_read","arguments":{"path":"src/lib.rs"}}}\n' "$n" "$n"
      read -r answer
      case "$n:$answer" in
        1:*'"id":1'*'"text":"denied"'*'"success":false'*) ok=false ;;
        2:*'"id":2'*'"text":"approved source"'*'"success":true'*) ok=true ;;
        3:*'"id":3'*'"text":"read failed"'*'"success":false'*) ok=false ;;
        *) exit 1 ;;
      esac
      printf '{"method":"item/completed","params":{"threadId":"review","turnId":"rev","item":{"type":"dynamicToolCall","id":"read%d","tool":"botd_read","arguments":{"path":"src/lib.rs"},"success":%s,"contentItems":[{"type":"inputText","text":"unverified output"}]}}}\n' "$n" "$ok"
    done
    echo '{"method":"item/completed","params":{"threadId":"review","turnId":"rev","item":{"type":"agentMessage","id":"reply","text":"Review complete"}}}'
    echo '{"method":"turn/completed","params":{"threadId":"review","turn":{"id":"rev","status":"completed"}}}'
    read -r _eof || exit 0
    exit 1 ;;
esac
case "$thread" in
  *baseInstructions*|*dynamicTools*) exit 1 ;;
  *developerInstructions*"You run as a plain session"*) ;;
  *) exit 1 ;;
esac
# Require the opaque ID recorded during the first daemon process. A new
# thread or a replay of the first prompt cannot satisfy the second turn.
history_id=01900000-abcd-7000-8000-123456789abc
metadata() {
  printf '{"id":%s,"result":{"model":"gpt-5.4","modelProvider":"openai","cwd":"%s","runtimeWorkspaceRoots":%s,"thread":{"id":"%s","ephemeral":false,"status":{"type":"idle"},"turns":[],"modelProvider":"openai","cwd":"%s","environments":%s},"sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}}\n' "$1" "$PWD" "$2" "$history_id" "$PWD" "$3"
}
case "$thread" in
  *'"ephemeral":false'*|*'"thread/resume"'*)
    for required in '"model":"gpt-5.4"' '"modelProvider":"openai"' '"approvalPolicy":"untrusted"' '"sandbox":"read-only"' "\"cwd\":\"$PWD\""; do
      case "$thread" in *"$required"*) ;; *) exit 1 ;; esac
    done
    case "$thread" in
      *'"thread/start"'*)
        case "$thread" in *'"environments":[]'*) ;; *) exit 1 ;; esac
        metadata 4 '[]' '[]'
        prompt='First local question'; reply='First reply'; rpc=5 ;;
      *'"thread/resume"'*)
        case "$thread" in *'"history":'*|*'"path":'*) exit 1 ;; esac
        case "$thread" in *'"excludeTurns":true'*"$history_id"*) ;; *) exit 1 ;; esac
        metadata 4 "[\"$PWD\"]" "[{\"environmentId\":\"local\",\"cwd\":\"$PWD\",\"runtimeWorkspaceRoots\":[\"$PWD\"]}]"
        read -r update
        case "$update" in *'"thread/settings/update"'*'"environments":[]'*"$history_id"*) ;; *) exit 1 ;; esac
        echo '{"id":5,"result":{}}'
        read -r verify
        case "$verify" in *'"cwd":'*|*'"path":'*|*'"history":'*) exit 1 ;; esac
        case "$verify" in *'"thread/resume"'*'"excludeTurns":true'*"$history_id"*) ;; *) exit 1 ;; esac
        metadata 6 '[]' '[]'
        prompt='Second local question'; reply='Second reply'; rpc=7 ;;
      *) exit 1 ;;
    esac
    read -r turn
    case "$turn" in *'"turn/start"'*'"environments":[]'*"$prompt"*"$history_id"*) ;; *) exit 1 ;; esac
    printf '{"id":%s,"result":{"turn":{"id":"turn-%s","status":"inProgress"}}}\n' "$rpc" "$rpc"
    if test -f "$CODEX_HOME/recovery-test"; then
      printf '%s\n' "$rpc" >> "$CODEX_HOME/submitted"
      if test "$rpc" = 5; then
        : > "$CODEX_HOME/simulate-signed-out"
        printf '{"method":"turn/completed","params":{"threadId":"%s","turn":{"id":"turn-5","status":"failed","error":{"message":"private-diagnostic","codexErrorInfo":{"responseTooManyFailedAttempts":{"httpStatusCode":401}}}}}}\n' "$history_id"
        read -r _eof || exit 0
        exit 1
      fi
    fi
    printf '{"method":"item/completed","params":{"threadId":"%s","turnId":"turn-%s","item":{"type":"agentMessage","id":"msg-%s","text":"%s"}}}\n' "$history_id" "$rpc" "$rpc" "$reply"
    printf '{"method":"turn/completed","params":{"threadId":"%s","turn":{"id":"turn-%s","status":"completed"}}}\n' "$history_id" "$rpc"
    read -r _eof || exit 0
    exit 1 ;;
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
