# RAM baseline

Status: template only. No Windows numbers have been recorded yet, so every
cell below is blank on purpose. Do not fill a cell from memory, from another
machine, or from a different build. The numbers come from one measurement session on the
Windows machine, following the steps at the bottom of this file. This is the
baseline table for #20.

## Method

- Script: `tools/measure-ram.ps1`, run from the repo root, for example
  `powershell -ExecutionPolicy Bypass -File .\tools\measure-ram.ps1 -Label settled-empty -BuildId <build> -MachineLabel <label> -DetailCsv .\ram-detail.csv`
- One profile, release build, same machine, same synthetic conversation for
  every row. Synthetic on purpose, so no real chat content is ever near a
  log. Keep every other profile closed for the whole run.
- The script walks the shell process tree by ancestry, so app-owned
  WebView2 processes are counted once and unrelated Edge or other apps'
  WebView2 instances are excluded by construction. A creation-time check
  guards against PID reuse producing a false parent link. If more than one candidate
  shell root is running, the script stops and asks for `-RootPid` instead of
  guessing which tree to measure.
- Each scenario takes 3 samples by default and appends one CSV row per
  sample plus one median row to `ram-baseline.csv`. The table is filled from
  the median rows only. The median row also carries the peak sample, which
  is the streaming peak figure.
- Reported numbers are private working set and private bytes in MiB, for the
  whole tree and split into shell, WebView2 descendants, and any other
  descendants, plus process counts. Private working set is
  `WorkingSetPrivate` and private bytes is `PrivateBytes` from
  `Win32_PerfFormattedData_PerfProc_Process`. Private bytes is close to, but
  not identical to, Task Manager's commit size, so do not mix numbers from
  the two sources in one table.
- Every row is stamped with build id, machine label, OS build, and the
  WebView2 runtime version read from the running tree. The optional detail
  CSV (`-DetailCsv`) is the per-process record of what was counted.
- No chat contents, window titles, command lines, or file paths are written
  to any output. Process names, PIDs, counts, and memory numbers only. The
  WebView2 runtime version is read from the executable's version info; the
  path itself never leaves memory.
- The WebView2 process count column doubles as the native-mode proof:
  native-only mode must read zero, and the script prints a clear warning
  if it does not. The current native-replay renderer uses WebView2, so its
  count is expected to be nonzero. Replay numbers stay labelled replay and
  are never averaged with live numbers.
- First run on the Windows machine is a smoke test. One labelled sample
  is written to the CSV and the total is checked against Task Manager's private
  working set for the shell plus its WebView2 children before any baseline
  row is trusted. The script has not run on Windows yet.

Build: [commit or version]  Machine: [label]  OS build: [from CSV]
WebView2 runtime: [from CSV]  GPU acceleration: [on/off]  Date: [date]

| Scenario | Mode | Total private WS MiB | Total private bytes MiB | Shell WS MiB | WebView2 WS MiB | Processes | WebView2 processes | Notes |
|---|---|---|---|---|---|---|---|---|
| Settled empty chat | webview | | | | | | | |
| 500 turns with code, settled | webview | | | | | | | |
| Streaming, median of samples | webview | | | | | | | |
| Streaming, peak sample | webview | | | | | | | peak columns from the median row |
| Hidden 60 s (suspended) | webview | | | | | | | |
| Destroyed (tray resident only) | webview | | | | | | | destroy is opt-in, enabled for this row only |
| Restored after destroy, settled | webview | | | | | | | plus restore time below |
| After 10x open/close, settled | webview | | | | | | | retained growth compared with the first settled row |
| Settled empty chat | native or native-replay | | | | | | | zero required only for native-only mode; replay labelled separately |
| 500 turns with code, settled | native or native-replay | | | | | | | |
| Streaming or replay playback | native or native-replay | | | | | | | |

Restore time, destroy to interactive composer: [ ] s, median of 3, stopwatch.
Draft check: type a draft, hide, restore, draft intact [yes/no]. Destroy
with a draft present: behaviour noted, not assumed [what happened].
Scroll check on the 500-turn chat: [describe smoothness and any stutter].

Active RAM delta, native-only vs WebView2 at 500 turns (when available): [ ] MiB private WS.
Assessment of the result: [one paragraph, including if the saving is small]

## The Windows measurement session

The numbers cannot be produced anywhere else. One session, in outline:

1. Build or install the release build to be measured. Write down the commit
   or version. That string goes in every command as `-BuildId`.
2. Prepare one synthetic conversation you can reuse for every row: a chat
   with about 500 turns including code blocks, in the one profile you will
   measure. Keep every other profile closed for the whole run.
3. Smoke test: open the app to an empty chat, let it settle 30 seconds, run
   the script with `-Label smoke` and `-DetailCsv .\ram-detail.csv`. Check
   the CSV landed, the WebView2 count is not zero, and the total is in the
   same ballpark as Task Manager's private working set for the shell plus
   its WebView2 children. Smoke rows never enter the table.
4. Settled empty: fresh empty chat, settle 30 s, run `-Label settled-empty`.
5. 500 turns: open the synthetic conversation, scroll to the bottom, settle
   30 s, run `-Label 500-turns-code`. Note scroll behaviour while
   you are there.
6. Streaming: start a long reply in that conversation and, while it is
   streaming, run `-Label streaming -IntervalSeconds 2`. If the reply ends
   before the samples finish, rerun it. A half-streamed row is worse than
   no row.
7. Hidden: hide the window to the tray, wait 60 s, run `-Label hidden-60s`
   from a terminal that is already open. Do not summon the window to check
   on it first, that ends the scenario.
8. Destroyed: only if you are willing to enable destroy for this row. Turn
   on Enable destroy, use Destroy now, wait 15 s, run `-Label destroyed`.
   Expect shell-only numbers and a WebView2 count of zero. Turn destroy
   back off afterwards if that is your normal setting, and note the setting
   in the table either way.
9. Restored: summon the window and time it with a stopwatch, from the
   summon action to the composer accepting typed characters. Three times,
   median goes in the table. Then settle 30 s and run `-Label restored`.
10. Open/close x10: hide and summon ten times, settle 30 s, run
    `-Label after-10-open-close`. Compare against the settled rows. Growth
    that does not come back is the finding.
11. Draft check: type a draft, hide, wait a minute, restore, confirm the
    draft is intact. Note what destroy does to a draft separately, on a
    throwaway draft, and write down what actually happened.
12. Native rows wait for the native transcript to exist. When it does,
    repeat steps 4 to 6 with `-Mode native`, or `-Mode native-replay` if it
    is local replay, and record the actual WebView2 count in every row. Require zero only
    for a genuinely native-only renderer, not the current WebView2 replay.
13. Fill the table from the median rows only, paste the CSV (or attach it)
    on #20 with the build id, and write the one-paragraph read, including
    if the saving is disappointing.

Destroy stays opt-in and session handling is untouched, per #20.
