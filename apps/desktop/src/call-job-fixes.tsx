// The buttons of a call job that needs the owner: Try again, or the Settings row that holds the
// cause. Setup and a meeting's page show the same buttons, so a job reads the same in both.
import { Button } from "@lifefs/ui";
import { type JobFix, useRequeueCallJob } from "./call-jobs";
import type { CallJob } from "./gen/bindings";
import { useOpenSettings } from "./open-settings";
import { failureMessage } from "./server/api";

export function JobFixButtons({
  job,
  fixes,
  variant,
}: {
  readonly job: CallJob;
  readonly fixes: readonly JobFix[];
  readonly variant: "primary" | "tinted";
}) {
  const requeue = useRequeueCallJob();
  const settings = useOpenSettings();
  const errorMessage = requeue.isError ? failureMessage(requeue.error) : settings.errorMessage;
  return (
    <div className="flex flex-col items-end gap-1">
      <div className="flex gap-2">
        {fixes.map((fix) => {
          switch (fix.kind) {
            case "requeue":
              return (
                <Button
                  key="requeue"
                  size="sm"
                  variant={variant}
                  isPending={requeue.isPending}
                  onClick={() => {
                    requeue.mutate(job.folder);
                  }}
                >
                  Try again
                </Button>
              );
            case "open_row":
              return (
                <Button
                  key={fix.row}
                  size="sm"
                  variant={variant}
                  onClick={() => {
                    settings.openRow(fix.row);
                  }}
                >
                  {fix.label}
                </Button>
              );
          }
        })}
      </div>
      {errorMessage === null ? null : (
        <p role="alert" className="text-caption text-danger">
          {errorMessage}
        </p>
      )}
    </div>
  );
}
