//! Deterministic executable peer for native ACP transport contract tests.
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

fn emit(value: Value) {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{value}").unwrap();
    stdout.flush().unwrap();
}
fn reply(id: &Value, result: Value) {
    emit(json!({"jsonrpc":"2.0","id":id,"result":result}));
}
fn update(sid: &str, text: &str) {
    emit(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text},"_meta":{"messageId":"m-1","claudeCode":{"parentToolUseId":"nested"}}}}}),
    );
}
fn ask(id: &str, method: &str, params: Value) {
    emit(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
}

fn main() {
    let mut active = Value::Null;
    let mut sid = "fixture-session".to_string();
    let mut terminal = String::new();
    let mut cancelled = false;
    let auth_mode = std::env::var("FIXTURE_AUTH").unwrap_or_default();
    let mut authenticated = false;
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let value: Value = serde_json::from_str(&line).unwrap();
        if let Ok(path) = std::env::var("FIXTURE_CAPTURE") {
            use std::fs::OpenOptions;
            let mut f = OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .unwrap();
            writeln!(f, "{}", line).unwrap();
        }
        let id = &value["id"];
        let params = &value["params"];
        match value["method"].as_str() {
            Some("initialize") => {
                if std::env::var("FIXTURE_SETUP_EXIT")
                    .ok()
                    .is_some_and(|path| std::path::Path::new(&path).exists())
                {
                    std::process::exit(99);
                }
                assert_eq!(params["protocolVersion"], 1);
                assert_eq!(params["clientCapabilities"]["terminal"], true);
                let method = match auth_mode.as_str() {
                    "terminal" => {
                        json!({"id":"login","name":"Terminal login","type":"terminal","args":["login"],"env":{"AUTH_FIXTURE":"yes"}})
                    }
                    "env" => {
                        json!({"id":"key","name":"API key","type":"env_var","vars":[{"name":"FIXTURE_API_KEY","secret":true}]})
                    }
                    "gateway" => json!({"id":"gateway","name":"Gateway","_meta":{"gateway":{}}}),
                    _ => json!({"id":"login","name":"Sign in"}),
                };
                reply(
                    id,
                    json!({"protocolVersion":1,"agentInfo":{"name":"codex-acp","version":"2.2.2"},"_meta":{"steering":{"supported":true}},"authMethods":[method],"agentCapabilities":{"auth":{"logout":{}},"loadSession":true,"sessionCapabilities":{"fork":{},"resume":{},"additionalDirectories":{}},"mcpCapabilities":{"http":true},"_meta":{"jetbrains":{"air":{"fork":{"version":1,"inclusive":true}}}}}}),
                );
            }
            Some("session/new") => {
                if auth_mode == "required" && !authenticated {
                    emit(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Authentication required"}}),
                    );
                } else {
                    let mut response = json!({"sessionId":sid,"configOptions":[{"id":"model","name":"Model","type":"select","currentValue":"one","options":[{"value":"one","name":"One"},{"value":"two","name":"Two"}]}]});
                    match std::env::var("FIXTURE_CURSOR_MODES").as_deref(){Ok("mode")=>response["modes"]=json!({"currentModeId":"agent","availableModes":[{"id":"agent","name":"Agent"},{"id":"ask","name":"Ask"},{"id":"plan","name":"Plan"}]}),Ok("config")=>response["configOptions"].as_array_mut().unwrap().push(json!({"id":"mode","type":"select","name":"Mode","currentValue":"agent","options":[{"value":"agent","name":"Agent"},{"value":"plan","name":"Plan"}]})),_=>{}}
                    reply(id, response);
                    if !auth_mode.is_empty() {
                        emit(
                            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"help","description":"Help"}]}}}),
                        );
                    }
                }
            }
            Some("session/resume") | Some("session/load") => {
                sid = params["sessionId"].as_str().unwrap().into();
                reply(id, json!({"configOptions":[]}));
            }
            Some("session/set_config_option") => {
                reply(
                    id,
                    json!({"configOptions":[{"id":params["configId"],"currentValue":params["value"],"type":"select","name":"Model","options":[]}]}),
                );
            }
            Some("session/set_mode") | Some("logout") => reply(id, json!({})),
            Some("authenticate") => {
                authenticated = true;
                if auth_mode == "terminal" {
                    panic!("terminal auth must not call authenticate")
                }
                if auth_mode == "legacy" {
                    active = id.clone();
                    ask(
                        "auth-terminal",
                        "terminal/create",
                        json!({"command":"/bin/sh","args":["-c","printf authenticated"],"env":[{"name":"AUTH_TEST","value":"yes"}]}),
                    );
                } else {
                    reply(id, json!({"_meta":params["_meta"]}));
                }
            }
            Some("session/fork") => reply(
                id,
                json!({"sessionId":"forked-session","_meta":params["_meta"]}),
            ),
            Some("_session/steering") => {
                assert_eq!(
                    params["_meta"]["steering"]["idleBehavior"],
                    "promptRequired"
                );
                let text = params["prompt"][0]["text"].as_str().unwrap_or("");
                if text == "fallback" {
                    reply(id, json!({"outcome":"promptRequired"}));
                } else if text == "external" {
                    reply(&active, json!({"stopReason":"end_turn"}));
                    emit(
                        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":"session_info_update","_meta":{"codex":{"threadStatus":{"type":"idle"}}}}}}),
                    );
                    reply(id, json!({"outcome":"startedNewTurn"}));
                    update(&sid, "external output");
                    emit(
                        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":"session_info_update","_meta":{"codex":{"threadStatus":{"type":"idle"}}}}}}),
                    );
                } else {
                    reply(id, json!({"outcome":"injected"}));
                    update(&sid, text);
                }
            }
            Some("session/prompt") => {
                active = id.clone();
                cancelled = false;
                let text = params["prompt"][0]["text"].as_str().unwrap_or("");
                if text.contains("[project-error-fixture]") {
                    emit(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":"Typed project fixture error","data":{"details":"retained"}}}),
                    );
                    continue;
                }
                match text {
                    "fork-point" => {
                        emit(
                            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":"agent_message_chunk","messageId":format!("message-{}",id),"content":{"type":"text","text":"A completed answer."}}}}),
                        );
                        reply(id, json!({"stopReason":"end_turn"}));
                    }
                    "native-child-fixture" | "native-child-final" => {
                        for (session, update) in [
                            (
                                sid.clone(),
                                json!({"sessionUpdate":"tool_call","toolCallId":"parent-child","title":"Subagent","kind":"other","status":"in_progress","rawInput":{"prompt":"Inspect the native child transcript."}}),
                            ),
                            (
                                sid.clone(),
                                json!({"sessionUpdate":"subagent_update","sessionId":"fixture-child","title":"Curie","state":{"state":"running"},"capabilities":{"cancel":{}}}),
                            ),
                            (
                                "fixture-child".into(),
                                json!({"sessionUpdate":"agent_message_chunk","messageId":"child-message","content":{"type":"text","text":"Child result stays in its own conversation."}}),
                            ),
                            (
                                "fixture-child".into(),
                                json!({"sessionUpdate":"tool_call","toolCallId":"child-read","title":"Read","kind":"read","status":"completed"}),
                            ),
                            (
                                sid.clone(),
                                json!({"sessionUpdate":"subagent_update","sessionId":"fixture-child","state":{"state":"idle","stopReason":"end_turn"}}),
                            ),
                            (
                                sid.clone(),
                                json!({"sessionUpdate":"tool_call_update","toolCallId":"parent-child","status":"completed"}),
                            ),
                            (
                                sid.clone(),
                                json!({"sessionUpdate":"agent_message_chunk","messageId":"parent-message","content":{"type":"text","text":"Parent finished after the child."}}),
                            ),
                        ] {
                            if text == "native-child-final"
                                && update["sessionUpdate"] == "subagent_update"
                                && update["state"]["state"] == "idle"
                            {
                                emit(
                                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture-child","update":{"sessionUpdate":"agent_message_chunk","messageId":"child-final-message","content":{"type":"text","text":"The child final answer is visible after its tools."}}}}),
                                );
                            }
                            emit(
                                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":update}}),
                            );
                        }
                        reply(id, json!({"stopReason":"end_turn"}));
                    }
                    "cursor-direct-edit" => emit(
                        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":"tool_call","toolCallId":"edit-without-approval","title":"Edit file","kind":"edit","status":"in_progress"}}}),
                    ),
                    "tool-owner-start" => {
                        emit(
                            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":"tool_call","toolCallId":"late-tool","title":"Earlier tool","kind":"read","status":"in_progress"}}}),
                        );
                        reply(id, json!({"stopReason":"end_turn"}));
                    }
                    "tool-owner-late" => {
                        emit(
                            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":"tool_call_update","toolCallId":"late-tool","status":"completed"}}}),
                        );
                        update(&sid, "current-turn");
                        reply(id, json!({"stopReason":"end_turn"}));
                    }
                    "stall" => update(&sid, "partial"),
                    "permission" => ask(
                        "permission-1",
                        "session/request_permission",
                        json!({"sessionId":sid,"toolCall":{"toolCallId":"tool-1","title":"Write a file","kind":"edit"},"options":[{"optionId":"allow","name":"Allow","kind":"allow_once"},{"optionId":"reject","name":"Reject","kind":"reject_once"}]}),
                    ),
                    "write" => ask(
                        "write-1",
                        "fs/write_text_file",
                        json!({"sessionId":sid,"path":std::env::var("FIXTURE_FILE").unwrap(),"content":"first\nsecond\nthird\n"}),
                    ),
                    "read" => ask(
                        "read-1",
                        "fs/read_text_file",
                        json!({"sessionId":sid,"path":std::env::var("FIXTURE_FILE").unwrap(),"line":2,"limit":1}),
                    ),
                    "shutdown-process-tree" => ask(
                        "terminal-background",
                        "terminal/create",
                        json!({"sessionId":sid,"command":"/bin/sh","args":["-c","trap '' TERM HUP; echo $$ > process-parent.pid; /bin/sh -c 'trap : TERM HUP; echo $$ > process-child.pid; while :; do sleep 1; done' & wait"]}),
                    ),
                    "background-terminal" => ask(
                        "terminal-background",
                        "terminal/create",
                        json!({"sessionId":sid,"command":"/bin/sh","args":["-c","printf 'Background process ready 世界\n'; while :; do sleep 1; done"]}),
                    ),
                    "terminal" => ask(
                        "terminal-create",
                        "terminal/create",
                        json!({"sessionId":sid,"command":"/bin/sh","args":["-c","printf 'αβγδε'; printf 'tail' >&2"],"outputByteLimit":9}),
                    ),
                    "error" => emit(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":"Typed error","data":{"details":"retained"}}}),
                    ),
                    "auth" => emit(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Sign in again"}}),
                    ),
                    "exit" => std::process::exit(23),
                    text => {
                        update(&sid, text);
                        reply(id, json!({"stopReason":"end_turn"}));
                    }
                }
            }
            Some("session/cancel") => {
                cancelled = true;
                reply(&active, json!({"stopReason":"cancelled"}));
            }
            Some(_) if !id.is_null() => {
                emit(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"not found"}}))
            }
            None => match id.as_str() {
                Some("auth-terminal") => {
                    reply(
                        &active,
                        json!({"authenticated":true,"terminalId":value["result"]["terminalId"]}),
                    );
                }
                Some("permission-1") => {
                    if value["result"]["outcome"]["outcome"] == "cancelled" {
                        if !cancelled {
                            reply(&active, json!({"stopReason":"cancelled"}));
                        }
                    } else {
                        update(&sid, "permission accepted");
                        reply(&active, json!({"stopReason":"end_turn"}));
                    }
                }
                Some("write-1") => {
                    update(&sid, &value.to_string());
                    reply(&active, json!({"stopReason":"end_turn"}));
                }
                Some("read-1") => {
                    update(
                        &sid,
                        value["result"]["content"].as_str().unwrap_or("read error"),
                    );
                    reply(&active, json!({"stopReason":"end_turn"}));
                }
                Some("terminal-background") => {
                    update(
                        &sid,
                        &format!(
                            "Background process started: {}",
                            value["result"]["terminalId"].as_str().unwrap_or("missing")
                        ),
                    );
                    reply(&active, json!({"stopReason":"end_turn"}));
                }
                Some("terminal-create") => {
                    terminal = value["result"]["terminalId"].as_str().unwrap().into();
                    ask(
                        "terminal-wait",
                        "terminal/wait_for_exit",
                        json!({"sessionId":sid,"terminalId":terminal}),
                    );
                }
                Some("terminal-wait") => {
                    assert_eq!(value["result"]["exitCode"], 0);
                    ask(
                        "terminal-output",
                        "terminal/output",
                        json!({"sessionId":sid,"terminalId":terminal}),
                    );
                }
                Some("terminal-output") => {
                    update(&sid, &value["result"].to_string());
                    ask(
                        "terminal-release",
                        "terminal/release",
                        json!({"sessionId":sid,"terminalId":terminal}),
                    );
                }
                Some("terminal-release") => reply(&active, json!({"stopReason":"end_turn"})),
                _ => {}
            },
            _ => {}
        }
    }
}
