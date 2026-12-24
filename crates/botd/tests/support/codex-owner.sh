#!/bin/sh
set -eu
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
read -r thread
case "$thread" in
  *baseInstructions*|*dynamicTools*) exit 1 ;;
  *developerInstructions*"You run as a plain session"*) ;;
  *) exit 1 ;;
esac
for required in '"thread/start"' '"model":"gpt-5.4"' '"ephemeral":true' '"modelProvider":"openai"' '"environments":[]' '"selectedCapabilityRoots":[]'; do
  case "$thread" in *"$required"*) ;; *) exit 1 ;; esac
done
printf '{"id":3,"result":{"model":"gpt-5.4","modelProvider":"openai","cwd":"%s","thread":{"id":"thread-a","ephemeral":true,"modelProvider":"openai","cwd":"%s","environments":[]},"sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}}\n' "$PWD" "$PWD"
read -r turn
case "$turn" in *'"turn/start"'*'BOTD_SMOKE_OK'*) ;; *) exit 1 ;; esac
echo '{"id":4,"result":{"turn":{"id":"turn-a","status":"inProgress"}}}'
echo '{"method":"item/agentMessage/delta","params":{"threadId":"thread-a","turnId":"turn-a","itemId":"item","delta":"BOTD_"}}'
echo '{"method":"item/agentMessage/delta","params":{"threadId":"thread-a","turnId":"turn-a","itemId":"item","delta":"SMOKE_OK"}}'
echo '{"method":"item/completed","params":{"threadId":"thread-a","turnId":"turn-a","item":{"type":"agentMessage","id":"item","text":"BOTD_SMOKE_OK"}}}'
echo '{"method":"turn/completed","params":{"threadId":"thread-a","turn":{"id":"turn-a","status":"completed"}}}'
read -r _
