# Overnight jobs

Keep Anton running and the Windows computer awake. By default, Anton starts jobs when the computer is idle between 23:00 and 06:00 local time. Each job gets its own conversation. Anton works through the queue one job at a time.

## Plan the night

1. Open the night queue. Choose a project, or leave the project selector empty for a general task.
2. Describe one task and what you want to review in the morning. Add it to the queue. Use the arrows to move waiting jobs up or down, or remove a job with the × button.
3. Check the nightly limit. It defaults to 10% of a week's quota. Set it to 0% to prevent new overnight starts. If Anton cannot measure the remaining quota, jobs wait.
4. To begin before 23:00, use the start-now button. This also lets Anton start after recent computer use. Other resource limits still apply.

## Jobs to try

Queue these separately so you can review each result on its own.

- **Review a change.** “Compare the current changes with the project requirements. List any mismatches and point to the relevant files. Leave the files unchanged.”
- **Investigate a failing test.** “Run the failing test in a separate project copy. Report the command, the first failure and the smallest change you recommend. Stop if you need credentials.”
- **Draft a handoff.** “Read the project board and draft a morning checklist. Separate work ready for review from decisions that still need my input. Leave the board unchanged.”

## Review the morning report

Open each job's conversation to read the result, answer questions and inspect any changes before merging them. The report shows the job status and quota used when available. Jobs paused at the nightly limit or at 06:00 can continue the next night. For a failed job, read the reason before choosing to retry it tonight.
