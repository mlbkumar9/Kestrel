# Queue and Activity

This guide covers running jobs from the Queue page and reading what happened on the Activity page. Back to the [README](../../README.md).

## Queue

![Queue while a job is running](../images/queue-running.png)

Every remux and transcode goes through the queue. Press **Add to queue** on the Remux or Transcode page, or `Ctrl Enter`. The buttons that say **Remux N files** and **Start encode** queue the job and start the queue at once.

Each row shows the file name, the job type (Remux or Transcode), a settings summary, a progress bar, size and time, and the status.

- While a job runs, **Size and time** shows the size the output is heading for, its share of the original (`~640 MB - 31%`) and the time left. The estimate appears once enough of the file is written, and settles as the encode goes on. The header shows the position in the queue, the pass of a two-pass encode, frames per second, speed, ETA and elapsed time.
- When a job is done, it shows the output size, its share of the original and the time the job took.

Statuses: Queued, Encoding, Done, Skipped, Failed and Cancelled. A failed job shows the reason under its name.

A job keeps the settings it had when you queued it. Changing the page afterwards does not change queued jobs. This includes the engine, what to do with existing files, and dry run.

You can add jobs, or retry old ones, while the queue runs. They start when the current jobs are through, and the queue counts as finished after the last of them.

### Controls

- **Start**, **Pause** and **Resume** control the queue. Pause lets the running job finish, then holds the next one.
- **Stop** (the button in the header, or **Stop** in a row's menu) stops work. The header button stops the whole queue; the row menu stops that job only and the others go on. Kestrel removes the temporary file of a stopped job. Jobs that already finished keep their outputs.
- **Clear finished** removes completed rows from the list.
- Each row has a menu (the three-dot button) with **Show details** (opens the job in Activity), **Stop**, **Retry** (for a failed, cancelled or skipped job), **Remove** and **Reveal output** (shows the output file in your file manager).
- **When done**: Nothing, Notify, or Open output folder. Notify shows a toast. Open output folder reveals the last output.

The Queue page has no reorder control in 4.0. Jobs start in the order you added them. With **Parallel jobs** above 1 in [Settings](settings.md#behaviour), several jobs run at the same time.

### Closing while the queue runs

If you close the window during a run, Kestrel asks first. **Keep running** goes back to the queue. **Stop and close** stops the running jobs, deletes their unfinished files and closes.

### Queue status in the top bar

![Top bar with the queue pill](../images/top-bar.png)

While the queue runs, a pill in the [top bar](getting-started.md#the-top-bar) shows the progress, the current file, the percentage and the ETA, with a pause button. When the queue ends, the pill shows done or failed for 10 seconds. The **Start queue** button in the bar becomes **Pause** while jobs run, and **Resume** while it is paused.

## Activity

![Activity page with the details and log of a finished encode](../images/activity.png)

Activity shows what each job did. The list at the top has every job that ran since you opened Kestrel, with its start time, output size and share of the original, time taken, average speed and result. It keeps them when you press **Clear finished** in the queue.

Click a job, or pick it in the list box, to see its details:

- Size as a share of the original, space saved, time taken, and average speed with frames per second.
- Source and output side by side: size, bit rate, duration, video, audio and subtitles.
- Settings, engine, passes, frames, warnings, the error of a failed job, and both paths.

Below is the log:

| Level | Meaning |
|---|---|
| CMD | The exact FFmpeg or mkvmerge command line that ran. |
| INFO | Progress and status messages. |
| DONE | A job or the queue finished. |
| WARN | Something was changed or skipped, such as a dropped track or a fallback. |
| ERROR | A job failed. The tool's own message is included. |

A bell in the top bar shows how many warnings and errors you have not read. Opening Activity clears the count.

Pick **All jobs** to go back to the whole list. **Copy** puts the visible details and log on the clipboard. **Export...** saves it as `kestrel-activity.log`. **Clear** empties the log and forgets the jobs that have ended. Both live in memory and are gone when you close the app.

When a job fails, read Activity before anything else: the command line shows what Kestrel asked the tool to do, and the error line shows what the tool said. See [Troubleshooting](troubleshooting.md).

## Dry run

Dry run on the Remux page logs the commands without writing media. It applies to the remux jobs you queue while it is ticked, never to encodes. A dry run does not prove the real job works.

## Related

- [Remux and the track editor](remux.md)
- [Transcode, tab by tab](transcode.md)
