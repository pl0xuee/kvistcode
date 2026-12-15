use super::*;
use crate::model::{SubAgent, ToolKind};
use serde_json::json;

// Tool results as Claude Code writes them (scrubbed from real sessions).

fn command_output(id: &str, tasks: &str) -> String {
    format!(
        "```console\nCommand running in background with ID: {id}. Output is being written to: \
         {tasks}/{id}.output. You will be notified when it completes. To check interim output, \
         use Read on that file path.\nSession cwd remains /work/proj\n```"
    )
}

fn helper_output(id: &str, tasks: &str) -> String {
    format!(
        "Async agent launched successfully. (The agent's full output is saved, see below.)\n\
         agentId: {id} (internal ID - do not mention to user. Use SendMessage with to: '{id}' \
         to continue this agent.)\nThe agent is working in the background. You will be notified \
         automatically when it completes.\noutput_file: {tasks}/{id}.output\nDo NOT Read or tail \
         this file, it is the full transcript."
    )
}

fn monitor_output(id: &str) -> String {
    format!(
        "Monitor started (task {id}, expires in 30m unless the source ends first; you get one \
         notice at expiry — re-arm if you still need the watch). You will be notified on each \
         event. Keep working."
    )
}

fn call(seq: i64, ts: i64, id: &str, title: &str, output: &str) -> TimelineItem {
    TimelineItem {
        id: format!("i{seq}"),
        agent_id: "a".into(),
        seq,
        ts,
        body: ItemBody::ToolCall {
            tool_call_id: id.into(),
            title: title.into(),
            tool_kind: ToolKind::Execute,
            status: ToolStatus::Completed,
            locations: Vec::new(),
            diffs: Vec::new(),
            output: output.into(),
            command: None,
            images: Vec::new(),
            subagent: None,
            parent_tool_call_id: None,
        },
    }
}

fn helper_call(seq: i64, ts: i64, id: &str, output: &str) -> TimelineItem {
    let mut it = call(seq, ts, id, "Review the diff", output);
    if let ItemBody::ToolCall {
        tool_kind,
        subagent,
        ..
    } = &mut it.body
    {
        *tool_kind = ToolKind::Think;
        *subagent = Some(SubAgent {
            kind: Some("general-purpose".into()),
            background: true,
            ..SubAgent::default()
        });
    }
    it
}

fn child(seq: i64, ts: i64, parent: &str, title: &str) -> TimelineItem {
    let mut it = call(seq, ts, &format!("c{seq}"), title, "");
    if let ItemBody::ToolCall {
        parent_tool_call_id,
        ..
    } = &mut it.body
    {
        *parent_tool_call_id = Some(parent.into());
    }
    it
}

const NOW: i64 = 100 * 3600 * 1000;
const TASKS: &str = "/tmp/claude-1000/-work-proj/6a5ad1cf/tasks";

fn ids(l: &[TaskLaunch]) -> Vec<(&str, TaskKind)> {
    l.iter().map(|l| (l.task_id.as_str(), l.kind)).collect()
}

#[test]
fn launch_results_are_recognised() {
    let (id, file) = parse_command_launch(&command_output("b5b9oy4va", TASKS)).unwrap();
    assert_eq!(id, "b5b9oy4va");
    assert_eq!(file.as_deref(), Some(&*format!("{TASKS}/b5b9oy4va.output")));

    let (id, file) = parse_helper_launch(&helper_output("a59e48618094277f5", TASKS)).unwrap();
    assert_eq!(id, "a59e48618094277f5");
    assert_eq!(
        file.as_deref(),
        Some(&*format!("{TASKS}/a59e48618094277f5.output"))
    );

    let (id, span) = parse_monitor_launch(&monitor_output("b5rwv8gc2")).unwrap();
    assert_eq!(id, "b5rwv8gc2");
    assert_eq!(span, Some(30 * 60 * 1000));
    assert_eq!(
        parse_monitor_launch("Monitor started (task x1, expires in 2h)")
            .unwrap()
            .1,
        Some(2 * 3600 * 1000)
    );
}

#[test]
fn ordinary_output_is_not_a_launch() {
    // Words from code a command printed, not a launch result.
    for out in [
        "agentId: string;\noutput_file: /x/tasks/y.output",
        "  item.agentId: item\n",
        "grep: Command running in background with ID: x",
        "Monitor started",
        "",
    ] {
        assert!(parse_command_launch(out).is_none(), "{out}");
        assert!(parse_helper_launch(out).is_none(), "{out}");
        assert!(parse_monitor_launch(out).is_none(), "{out}");
    }
    // A failed call launched nothing; a helper's own calls aren't the agent's.
    let mut failed = call(1, NOW - 10, "t1", "sleep", &command_output("b1", TASKS));
    if let ItemBody::ToolCall { status, .. } = &mut failed.body {
        *status = ToolStatus::Failed;
    }
    let mut nested = call(2, NOW - 10, "t2", "sleep", &command_output("b2", TASKS));
    if let ItemBody::ToolCall {
        parent_tool_call_id,
        ..
    } = &mut nested.body
    {
        *parent_tool_call_id = Some("h".into());
    }
    assert!(launches([&failed, &nested], 0, NOW).is_empty());
}

#[test]
fn launches_since_the_process_came_up_and_not_too_old() {
    let items = [
        call(
            1,
            NOW - 13 * 3600 * 1000,
            "t1",
            "x",
            &command_output("bold", TASKS),
        ),
        call(2, NOW - 60_000, "t2", "x", &command_output("bprev", TASKS)),
        call(3, NOW - 5_000, "t3", "x", &command_output("bcmd", TASKS)),
        helper_call(4, NOW - 4_000, "t4", &helper_output("ahelp", TASKS)),
        call(5, NOW - 3_000, "t5", "Monitor", &monitor_output("bmon")),
    ];
    let found = launches(items.iter(), NOW - 30_000, NOW);
    assert_eq!(
        ids(&found),
        [
            ("bmon", TaskKind::Monitor),
            ("ahelp", TaskKind::Helper),
            ("bcmd", TaskKind::Command),
        ]
    );
    assert_eq!(found[0].expires_at, Some(NOW - 3_000 + 30 * 60 * 1000));
    // Before the process came up: only the 12-hour limit applies.
    assert_eq!(launches(items.iter(), 0, NOW).len(), 4);
    // A restart (a later `since`) drops everything the old process ran.
    assert!(launches(items.iter(), NOW, NOW).is_empty());
}

#[test]
fn the_timeline_can_show_a_task_ended() {
    let read_exit = {
        let mut it = call(
            3,
            NOW - 1_000,
            "t3",
            &format!("cat {TASKS}/bdone.output"),
            "```console\nok\n[exited with code 0]\n```",
        );
        if let ItemBody::ToolCall { command, .. } = &mut it.body {
            *command = Some(format!("cat {TASKS}/bdone.output"));
        }
        it
    };
    let items = [
        call(1, NOW - 9_000, "t1", "x", &command_output("bdone", TASKS)),
        call(2, NOW - 8_000, "t2", "x", &command_output("bstop", TASKS)),
        read_exit,
        call(
            4,
            NOW - 500,
            "t4",
            "TaskStop",
            r#"{"message":"Successfully stopped task: bstop (gh run watch 1)"}"#,
        ),
        call(5, NOW - 400, "t5", "Monitor", &monitor_output("bexp")),
    ];
    assert!(launches(items.iter(), 0, NOW)
        .iter()
        .all(|l| l.task_id == "bexp"));
    // A Monitor past its expiry has stopped.
    assert!(launches(items.iter(), 0, NOW + 31 * 60 * 1000).is_empty());
}

#[test]
fn a_helper_that_handed_back_is_done_unless_messaged_again() {
    let launch = helper_call(1, NOW - 9_000, "h1", &helper_output("a7298364f", TASKS));
    let working = [
        launch.clone(),
        child(2, NOW - 8_000, "h1", "Read /work/a.rs"),
    ];
    assert_eq!(launches(working.iter(), 0, NOW).len(), 1);

    let reported = [
        launch.clone(),
        child(2, NOW - 8_000, "h1", "Read /work/a.rs"),
        child(3, NOW - 7_000, "h1", "SubagentHandback"),
    ];
    assert!(launches(reported.iter(), 0, NOW).is_empty());

    let resumed = [
        launch,
        child(2, NOW - 8_000, "h1", "SubagentHandback"),
        call(
            3,
            NOW - 6_000,
            "s1",
            "SendMessage",
            "Message sent to a7298364f.",
        ),
    ];
    assert_eq!(launches(resumed.iter(), 0, NOW).len(), 1);
}

struct Tmp(PathBuf);
impl Tmp {
    fn new() -> Tmp {
        let p = std::env::temp_dir().join(format!("kvistcode-bg-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p.canonicalize().unwrap())
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn launch(kind: TaskKind, id: &str, file: Option<PathBuf>) -> TaskLaunch {
    TaskLaunch {
        kind,
        task_id: id.into(),
        output_file: file.map(|f| f.to_string_lossy().into_owned()),
        launched_at: NOW - 1_000,
        expires_at: (kind == TaskKind::Monitor).then_some(NOW + 60_000),
    }
}

#[test]
fn a_command_runs_until_its_file_has_the_exit_line() {
    let tmp = Tmp::new();
    let tasks = tmp.0.join("tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    let file = tasks.join("bcmd.output");
    std::fs::write(&file, "Run 1 in progress\n").unwrap();
    let l = launch(TaskKind::Command, "bcmd", Some(file.clone()));
    let now = SystemTime::now();
    assert_eq!(task_state(&l, &[], None, now, NOW), TaskState::Running);
    assert_eq!(running(std::slice::from_ref(&l), &[], NOW).commands, 1);

    std::fs::write(&file, "Run 1 in progress\ndone\n\n[exited with code 1]\n").unwrap();
    assert_eq!(task_state(&l, &[], None, now, NOW), TaskState::Finished);
    assert_eq!(running(&[l], &[], NOW), BackgroundTasks::default());

    // Missing, or a path that isn't `<…>/tasks/<id>.output`: no claim.
    let gone = launch(TaskKind::Command, "bgone", Some(tasks.join("bgone.output")));
    assert_eq!(task_state(&gone, &[], None, now, NOW), TaskState::Unknown);
    let other = tmp.0.join("notes.txt");
    std::fs::write(&other, "x").unwrap();
    let odd = launch(TaskKind::Command, "notes", Some(other));
    assert_eq!(task_state(&odd, &[], None, now, NOW), TaskState::Unknown);
    let dotted = TaskLaunch {
        output_file: Some(format!("{}/tasks/../tasks/bcmd.output", tmp.0.display())),
        ..launch(TaskKind::Command, "bcmd", None)
    };
    assert_eq!(task_state(&dotted, &[], None, now, NOW), TaskState::Unknown);
}

#[test]
fn a_monitor_runs_until_it_expires_or_ends() {
    let tmp = Tmp::new();
    let tasks = tmp.0.join("tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    let now = SystemTime::now();
    let l = launch(TaskKind::Monitor, "bmon", None);
    assert_eq!(task_state(&l, &[], None, now, NOW), TaskState::Running);
    assert_eq!(
        task_state(&l, &[], None, now, NOW + 61_000),
        TaskState::Finished
    );
    // The session's tasks folder comes from another launch's result.
    let cmd = launch(TaskKind::Command, "bcmd", Some(tasks.join("bcmd.output")));
    assert_eq!(tasks_dir(&[l.clone(), cmd.clone()]), Some(tasks.clone()));
    std::fs::write(tasks.join("bmon.output"), "event\n[exited with code 0]\n").unwrap();
    assert_eq!(
        task_state(&l, &[], Some(&tasks), now, NOW),
        TaskState::Finished
    );
    assert_eq!(running(&[l, cmd], &[], NOW).monitors, 0);
}

#[cfg(unix)]
fn transcript(lines: &[serde_json::Value]) -> String {
    lines.iter().map(|l| format!("{l}\n")).collect()
}

#[cfg(unix)]
#[test]
fn a_helper_is_read_from_its_transcript() {
    let tmp = Tmp::new();
    let cfg = tmp.0.join("cfg");
    let subagents = cfg.join("projects/-work-proj/6a5ad1cf/subagents");
    std::fs::create_dir_all(&subagents).unwrap();
    let tasks = tmp.0.join("tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    let real = subagents.join("agent-ahelp.jsonl");
    let link = tasks.join("ahelp.output");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let roots = [cfg.clone()];
    let l = launch(TaskKind::Helper, "ahelp", Some(link.clone()));
    let now = SystemTime::now();

    let tool_use = json!({"type": "assistant", "message": {"role": "assistant",
        "stop_reason": "tool_use", "content": [{"type": "tool_use", "id": "t", "name": "Read",
        "input": {"file_path": "/work/proj/a.rs"}}]}});
    std::fs::write(&real, transcript(std::slice::from_ref(&tool_use))).unwrap();
    assert_eq!(task_state(&l, &roots, None, now, NOW), TaskState::Running);
    assert_eq!(running(std::slice::from_ref(&l), &roots, NOW).helpers, 1);

    // A fork-style helper ends with an assistant `end_turn`.
    let end = json!({"type": "assistant", "message": {"role": "assistant",
        "stop_reason": "end_turn", "content": [{"type": "text", "text": "Done."}]}});
    std::fs::write(&real, transcript(&[tool_use.clone(), end])).unwrap();
    assert_eq!(task_state(&l, &roots, None, now, NOW), TaskState::Finished);

    // Another ends with the result of `SubagentHandback`, which ends its turn.
    let handback = json!({"type": "assistant", "message": {"role": "assistant",
        "stop_reason": "tool_use", "content": [{"type": "tool_use", "id": "h",
        "name": "SubagentHandback", "input": {"message": "report"}}]}});
    let result = json!({"type": "user", "toolEndsTurn": true, "message": {"role": "user",
        "content": [{"type": "tool_result", "tool_use_id": "h", "content": "ok"}]}});
    std::fs::write(&real, transcript(&[tool_use, handback, result])).unwrap();
    assert_eq!(task_state(&l, &roots, None, now, NOW), TaskState::Finished);

    // A link outside the allowed config dirs is not followed.
    assert_eq!(task_state(&l, &[], None, now, NOW), TaskState::Unknown);
    let stray = tmp.0.join("agent-ahelp.jsonl");
    std::fs::write(&stray, "").unwrap();
    let link2 = tasks.join("astray.output");
    std::os::unix::fs::symlink(&stray, &link2).unwrap();
    let l2 = launch(TaskKind::Helper, "astray", Some(link2));
    assert_eq!(task_state(&l2, &roots, None, now, NOW), TaskState::Unknown);
    // A command's output file is never a link.
    let as_cmd = launch(TaskKind::Command, "ahelp", Some(link));
    assert_eq!(
        task_state(&as_cmd, &roots, None, now, NOW),
        TaskState::Unknown
    );
}

#[test]
fn wording() {
    let t = |commands, helpers, monitors| BackgroundTasks {
        commands,
        helpers,
        monitors,
    };
    assert_eq!(tasks_sentence(&t(0, 0, 0)), None);
    assert_eq!(
        tasks_sentence(&t(1, 0, 0)).as_deref(),
        Some("1 command is still running.")
    );
    assert_eq!(
        tasks_sentence(&t(0, 2, 0)).as_deref(),
        Some("2 helpers are still running.")
    );
    assert_eq!(
        tasks_sentence(&t(1, 2, 1)).as_deref(),
        Some("1 command, 2 helpers and 1 monitor are still running.")
    );
    assert_eq!(
        turn_end_body(None, &t(1, 0, 0)).as_deref(),
        Some("Finished its turn. 1 command is still running.")
    );
    assert_eq!(turn_end_body(None, &t(0, 0, 0)), None);
    let wf = Some("Finished its turn. A workflow is still running (5 agents).".to_string());
    assert_eq!(
        turn_end_body(wf.clone(), &t(0, 1, 0)).as_deref(),
        Some(
            "Finished its turn. A workflow is still running (5 agents). 1 helper is still running."
        )
    );
    assert_eq!(turn_end_body(wf.clone(), &t(0, 0, 0)), wf);
    // Counts only, in camelCase.
    assert_eq!(
        serde_json::to_value(t(1, 2, 0)).unwrap(),
        json!({"commands": 1, "helpers": 2, "monitors": 0})
    );
}

#[test]
fn launches_read_earlier_drop_what_has_aged_out_or_expired() {
    let launch = |id: &str, at: i64, expires: Option<i64>| TaskLaunch {
        kind: if expires.is_some() {
            TaskKind::Monitor
        } else {
            TaskKind::Command
        },
        task_id: id.into(),
        output_file: None,
        launched_at: at,
        expires_at: expires,
    };
    let now = TASK_MAX_AGE_MS + 1_000_000;
    let all = vec![
        launch("fresh", now - 1_000, None),
        launch("old", now - TASK_MAX_AGE_MS, None),
        launch("watching", now - 1_000, Some(now + 60_000)),
        launch("expired", now - 1_000, Some(now)),
    ];
    let ids: Vec<String> = still_current(&all, now)
        .into_iter()
        .map(|l| l.task_id)
        .collect();
    assert_eq!(ids, ["fresh", "watching"]);
}

/// What may still run, for keeping build output: launches of the current process however old
/// (a dev server started days ago), and more than the newest few.
#[test]
fn launches_of_any_age_keep_old_and_many() {
    let day = 24 * 3600 * 1000;
    let mut items = vec![
        call(1, NOW - 3 * day, "t1", "x", &command_output("bdev", TASKS)),
        call(2, NOW - 2 * day, "t2", "x", &command_output("bprev", TASKS)),
    ];
    for i in 0..10 {
        items.push(call(
            10 + i,
            NOW - 1_000 + i,
            &format!("u{i}"),
            "x",
            &command_output(&format!("b{i}"), TASKS),
        ));
    }
    // The process came up between the two old launches.
    let since = NOW - 2 * day - 1;
    let all = launches_of_any_age(items.iter(), since, NOW);
    assert_eq!(all.len(), 11, "{:?}", ids(&all));
    assert!(all.iter().any(|l| l.task_id == "bprev"));
    assert!(
        !all.iter().any(|l| l.task_id == "bdev"),
        "before the process"
    );
    // What the agent list shows stays limited.
    let shown = launches(items.iter(), since, NOW);
    assert!(shown.len() <= TASK_MAX);
    assert!(!shown.iter().any(|l| l.task_id == "bprev"));
}

/// The timeline narrowed to calls with a `TASK_CALL_MARKS` text (as the database finds them)
/// keeps every launch and every call that tells one ended.
#[test]
fn calls_with_a_task_mark_keep_every_launch_and_end() {
    let read_exit = {
        let mut it = call(
            4,
            NOW - 7_000,
            "t4",
            &format!("cat {TASKS}/bdone.output"),
            "```console\nok\n[exited with code 0]\n```",
        );
        if let ItemBody::ToolCall { command, .. } = &mut it.body {
            *command = Some(format!("cat {TASKS}/bdone.output"));
        }
        it
    };
    let items = [
        call(1, NOW - 9_000, "t1", "x", &command_output("bdone", TASKS)),
        call(2, NOW - 8_500, "t2", "x", &command_output("bstop", TASKS)),
        call(3, NOW - 8_000, "t3", "x", &command_output("brun", TASKS)),
        read_exit,
        call(5, NOW - 6_000, "t5", "npm test", "```console\nok\n```"),
        call(
            6,
            NOW - 5_000,
            "t6",
            "TaskStop",
            r#"{"message":"Successfully stopped task: bstop (gh run watch 1)"}"#,
        ),
        call(7, NOW - 4_000, "t7", "Monitor", &monitor_output("bmon")),
        helper_call(8, NOW - 3_000, "h1", &helper_output("a7298364f", TASKS)),
        call(9, NOW - 2_000, "t9", "Read", "fn main() {}"),
    ];
    let narrowed: Vec<&TimelineItem> = items
        .iter()
        .filter(|it| {
            let stored = serde_json::to_string(it).unwrap();
            TASK_CALL_MARKS.iter().any(|m| stored.contains(m))
        })
        .collect();
    assert_eq!(narrowed.len(), 7, "{narrowed:?}");
    let all = launches_of_any_age(items.iter(), 0, NOW);
    let found = launches_of_any_age(narrowed.iter().copied(), 0, NOW);
    assert_eq!(ids(&found), ids(&all));
    assert_eq!(
        ids(&found),
        [
            ("a7298364f", TaskKind::Helper),
            ("bmon", TaskKind::Monitor),
            ("brun", TaskKind::Command)
        ]
    );
}
