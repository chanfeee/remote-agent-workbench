#!/bin/sh
set -eu
root=$(cd "$(dirname "$0")" && pwd)
master=0
socket=
while test "$#" -gt 0; do
    case "$1" in
        -M) master=1; shift ;;
        -S) socket=$2; shift 2 ;;
        -o|-F|-p|-l|-i) shift 2 ;;
        -N|-T) shift ;;
        --) shift; break ;;
        *) shift ;;
    esac
done
test -n "$socket"

if test "$master" = 1; then
    count=0
    if test -f "$root/master-count"; then count=$(cat "$root/master-count"); fi
    count=$((count + 1))
    printf '%s\n' "$count" > "$root/master-count"
    node=$(cat "$root/next-node")
    printf '%s\n' "$node" > "$socket.node"
    printf '%s\n' "$count" > "$socket.number"
    : > "$socket"
    while test ! -f "$root/drop-master-$count"; do sleep 0.01; done
    if test -f "$root/children-$count"; then
        while IFS= read -r pid; do kill "$pid" 2>/dev/null || true; done < "$root/children-$count"
    fi
    rm -f "$socket"
    : > "$root/stopped-master-$count"
    exit 0
fi

node=$(cat "$socket.node")
number=$(cat "$socket.number")
IFS= read -r request
printf 'CALL\t%s\t%s\n' "$node" "$request" >> "$root/traffic"
method=$(printf '%s\n' "$request" | sed -n 's/.*"request":{"method":"\([^"]*\)".*/\1/p')
channel=$(printf '%s\n' "$request" | sed -n 's/.*"channel":"\([^"]*\)".*/\1/p')

case "$method" in
    hello)
        if test "$node" = node-a; then service=service-a; boot=boot-a; else service=service-b; boot=boot-b; fi
        printf '{"type":"result","data":{"protocol":__PROTOCOL_VERSION__,"identity":"fixture-installation","home":"/fixture","user":"fixture","hostname":"%s","version":"fixture","capabilities":["command-approval-v1","session-permissions-v1","execution-recovery-v1"],"service_instance":"%s","boot_id":"%s"}}\n' "$node" "$service" "$boot"
        ;;
    open_execution)
        printf '{"type":"result","data":{"channel":"%s"}}\n' "$channel"
        ;;
    inspect_execution)
        if test "$node" = node-a; then
            state=running
            reason=null
            owner=service-a
            boot=boot-a
        else
            state=other_node
            reason='"other_node"'
            owner=service-a
            boot=boot-a
        fi
        replay_floor=20
        if test -f "$root/replay-floor"; then replay_floor=$(cat "$root/replay-floor"); fi
        printf '{"type":"result","data":{"channel":"%s","service_instance":"%s","boot_id":"%s","state":"%s","reason":%s,"replay_floor":%s,"unknown_operations":1,"evidence_available":true}}\n' "$channel" "$owner" "$boot" "$state" "$reason" "$replay_floor"
        ;;
    attach_execution)
        after=$(printf '%s\n' "$request" | sed -n 's/.*"after":\([0-9][0-9]*\).*/\1/p')
        printf '{"type":"result","data":{"channel":"%s","cursor":%s}}\n' "$channel" "$after"
        printf '%s\n' "$$" >> "$root/children-$number"
        if test "$after" -lt 22; then
            printf '{"type":"event","data":{"cursor":22,"message":{"method":"fixture/cursor","params":{"cursor":22}}}}\n'
        fi
        while IFS= read -r frame; do
            printf 'FRAME\t%s\t%s\n' "$node" "$frame" >> "$root/traffic"
            frame_type=$(printf '%s\n' "$frame" | sed -n 's/.*"type":"\([^"]*\)".*/\1/p')
            if test "$frame_type" = execute; then
                operation=$(printf '%s\n' "$frame" | sed -n 's/.*"type":"execute","data":{"operation":"\([^"]*\)".*/\1/p')
                printf 'OP\t%s\n' "$operation" >> "$root/operations"
                : > "$root/first-operation-seen"
                executions=0
                if test -f "$root/execution-attempts"; then executions=$(cat "$root/execution-attempts"); fi
                executions=$((executions + 1))
                printf '%s\n' "$executions" > "$root/execution-attempts"
                effect_file="$root/effect-$operation"
                if test ! -f "$effect_file"; then
                    : > "$effect_file"
                    effects=0
                    if test -f "$root/effect-count"; then effects=$(cat "$root/effect-count"); fi
                    effects=$((effects + 1))
                    printf '%s\n' "$effects" > "$root/effect-count"
                fi
                if test "$executions" -ge 2; then
                    : > "$root/second-operation-seen"
                    printf '{"type":"event","data":{"cursor":23,"message":{"method":"remoteCodex/operationAccepted","params":{"operation":"%s"}}}}\n' "$operation"
                    printf '{"type":"event","data":{"cursor":24,"message":{"id":"fixture-turn-request","result":{"fixture":"executed-once"}}}}\n'
                fi
            fi
            if test "$frame_type" = detach; then exit 0; fi
        done
        ;;
    *)
        printf '{"type":"error","data":{"code":"FIXTURE_REQUEST","message":"unsupported fixture request","outcome_unknown":false}}\n'
        exit 1
        ;;
esac
