import { Section } from "@lifefs/ui";
import { useJobTransitionLists } from "../server/inspector-queries";
import type { JobView } from "../server/inspector-schema";
import { jobKindWord, jobStateWord } from "./labels";
import { LifecycleStrip, TransitionList } from "./transitions";

/** The transitions of one job, as the strip it walked and the list with causes. */
export function JobTransitions({ job }: { readonly job: JobView }) {
  const [list] = useJobTransitionLists([job]);
  const rows = list?.data ?? [];
  return (
    <Section title="Transitions" aside={`${jobKindWord(job.kind)} #${String(job.id)}`}>
      <LifecycleStrip rows={rows} wordOf={jobStateWord} />
      <TransitionList
        rows={rows}
        wordOf={jobStateWord}
        label={`Transitions of job ${String(job.id)}`}
      />
    </Section>
  );
}
