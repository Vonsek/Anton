# Anton project dashboard

The dashboard displays a hand-written report alongside goals and acceptance records from the repository. The interface is in Swedish. Each check carries equal weight. A passing check covers only the version and behavior described in its detail.

## Preview a fictional report

Run PowerShell from the repository root with Node.js 24 on your path. Keep the repository layout intact. The exporter reads `docs/plan/anton.md`, `docs/plan/acceptance.md`, the poster and the fonts under `assets/`.

This example creates a fresh temporary directory for the input and a separate empty directory for the site. The fixed date and inactive flag deliberately show a past update.

```powershell
$demo = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
$site = Join-Path $demo 'site'
$source = Join-Path $demo 'input.json'
New-Item -ItemType Directory -Path $site -Force | Out-Null
@'
{
  "work": {
    "at": "2026-01-01T12:00:00Z",
    "active": false,
    "title": "Sample preview",
    "text": "Prepared a fictional report.",
    "next": "Inspect the preview."
  },
  "versions": [{"name": "Demo", "ref": "sample", "detail": "Fictional version"}],
  "history": [{"at": "2026-01-01T12:00:00Z", "text": "Created the example."}],
  "checks": [{"group": "Demo", "name": "Preview", "state": "pending", "detail": "Awaiting inspection."}]
}
'@ | Set-Content -LiteralPath $source -Encoding utf8
node scripts/status/publish.mjs $source $site
if ($LASTEXITCODE -ne 0) { throw 'Dashboard export failed' }
node scripts/status/serve.mjs $site 19841
```

Open [the local dashboard](http://127.0.0.1:19841/). Press Ctrl+C to stop the server. To update the example in the same shell, edit `$source` and rerun the export and server commands. You can also export to the same directory while the server runs. The visible page checks for updates every 12 seconds.

## Prepare your own report

Keep the source file, test logs and collaborator files outside the site and the checkout. Anyone who can reach the server can read the exported text. Review every field before exporting. Validation cannot detect all private information. The exporter rejects unexpected files and subdirectories in the site directory.

- Use timestamps with a time zone. Update `work.at` only when activity is confirmed. An update becomes historical after ten minutes or when `active` is false.
- Keep each list nonempty. Use a unique group and name combination for each check. Valid states are `pending`, `partial`, `pass` and `fail`.
- The exporter derives the plan from the Markdown files. If the plan changes, check the row numbering and the corresponding Swedish descriptions in `ledger.sv.mjs` against `ledger.test.mjs`.
- The optional images tab uses only the filenames listed in `examples` in `status.mjs`. Only include reviewed test material with fictional content.

## Add a test run or a collaborator

The third server argument accepts a log from `scripts/run_tests.py` up to 4 MiB. An adjacent file with `.revision` appended to the log filename can identify the tested commit with a full lowercase Git SHA. The server extracts counters, result, modification time and revision. It leaves individual test messages in the log.

The fourth argument points to a separate collaborator update of at most 8 KiB. Use `-` for the log argument to show only the collaborator alongside the main report. Stop the original server before starting another on the same port.

In a Git checkout, use PowerShell 7 to create or replace `peer.json` in the existing private directory. Run this from the repository root in the same shell as the preview. Enter the expected branch name when prompted. The helper checks the branch and records the current commit. Omit `-Paus` to mark work as active.

```powershell
$expectedBranch = Read-Host 'Expected branch name'
pwsh -File scripts/status/Rapportera.ps1 -Repository (Get-Location).Path -Branch $expectedBranch -OutputDirectory $demo -Rubrik 'Preview review' -Nu 'Paused the sample review.' -Sedan 'Inspect the example.' -Paus
if ($LASTEXITCODE -ne 0) { throw 'Collaborator update failed' }
$peer = Join-Path $demo 'peer.json'
node scripts/status/serve.mjs $site 19841 - $peer
```

The collaborator file contains the same fields as `work` plus `ref`, a full lowercase Git SHA. Limit `title`, `text` and `next` to 48, 220 and 140 characters respectively. The server rereads this file on each report request. The main report can include a `review` with `at`, `ref`, `detail` and a state of `reading`, `changes`, `verified` or `declined`. A review appears only while the revisions match.

## Interpret optional sections

| Field | What to record |
| --- | --- |
| `swarm` | Give the observation time and an `areas` list. Each area has a unique name, a count and a description in `work`. Count each contributor once. |
| `digest` | Summarize changes with a date, note and uniquely named items linked to dashboard sections. |
| `handover` | Reference checks by unique name and describe the assessment and next step. |
| `stability` | Identify the target revision. Only results from that revision count toward its pass rate. Omit the test time and revision for pending checks. |
| `desktop` | Record verified events in order, starting with `backup` on the previous revision, followed by `build`, `profile`, `swap` and `startup` on the candidate. The installed version changes at `swap`. |

See `status.test.mjs` for example records, including comparison and search-quality measurements. The dashboard displays reported evidence. It does not install builds or run the checks.
