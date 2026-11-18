import { Empty } from "@lifefs/ui";

/** The inspector window is registered now; its views arrive with the inspector feature. */
export function InspectorPlaceholder() {
  return (
    <main className="px-8">
      <Empty title="Inspector">
        The dev inspector shows live calls, captions and jobs. It is not built yet.
      </Empty>
    </main>
  );
}
