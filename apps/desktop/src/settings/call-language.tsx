// The language of this Mac's calls (decision 62). The job host reads it when a call's job starts
// and pins it for that call, so a change applies to the next call.
import { AsyncView, Select, type SelectOption, Skeleton } from "@lifefs/ui";
import { useQuery } from "@tanstack/react-query";
import { type CallLanguage, type CallRoute, commands } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { filledState } from "../server/queries";
import { type DesktopPreferences, useChangePreference, usePreferences } from "./preferences";
import { callRouteKey } from "./local-models-query";
import { SettingError, SettingList, SettingRow } from "./rows";

/** Returns `list`, and fails to compile when it misses a `CallLanguage`. */
function everyLanguage<const List extends readonly (readonly [CallLanguage, string])[]>(
  list: List & ([Exclude<CallLanguage, List[number][0]>] extends [never] ? unknown : never),
): List {
  return list;
}

/** Every value the setting takes, by name, with Several languages last: it is not a language. */
const languages = everyLanguage([
  ["bg", "Bulgarian"],
  ["hr", "Croatian"],
  ["cs", "Czech"],
  ["da", "Danish"],
  ["nl", "Dutch"],
  ["en", "English"],
  ["et", "Estonian"],
  ["fi", "Finnish"],
  ["fr", "French"],
  ["de", "German"],
  ["el", "Greek"],
  ["hi", "Hindi"],
  ["hu", "Hungarian"],
  ["it", "Italian"],
  ["lv", "Latvian"],
  ["lt", "Lithuanian"],
  ["mt", "Maltese"],
  ["pl", "Polish"],
  ["pt", "Portuguese"],
  ["ro", "Romanian"],
  ["ru", "Russian"],
  ["sk", "Slovak"],
  ["sl", "Slovenian"],
  ["es", "Spanish"],
  ["sv", "Swedish"],
  ["uk", "Ukrainian"],
  ["multi", "Several languages"],
]);

const languageOptions: readonly SelectOption<CallLanguage>[] = languages.map(
  ([language, name]) => ({
    value: language,
    label: name,
  }),
);

function routeText(route: CallRoute): string {
  switch (route) {
    case "on_mac":
      return "Heard on this Mac. Deepgram hears only speech the Mac put no words to.";
    case "on_mac_only":
      return "Heard on this Mac only. Deepgram does not take this language.";
    case "deepgram":
      return "Speech goes to Deepgram through your server. Silence is not sent.";
    case "needs_speech_model":
      return "Install speech recognition above. Calls wait until it is on this Mac.";
    case "needs_multilingual_model":
      return "Install speech recognition above to transcribe this language.";
    case "models_unreadable":
      return "The models folder could not be read. Install speech recognition again above.";
  }
}

/** The route the job host gives the next call, with the models installed now. */
function useRoute(language: CallLanguage) {
  // The speech set's query refreshes this one when its install finishes.
  return useQuery({
    queryKey: callRouteKey(language),
    queryFn: () => commands.callLanguageRoute(language),
  });
}

function CallLanguageRow({ preferences }: { readonly preferences: DesktopPreferences }) {
  const change = useChangePreference();
  const route = useRoute(preferences.call_language);
  return (
    <div className="flex flex-col gap-2">
      <SettingList label="Call language">
        <SettingRow
          title="Call language"
          subtitle={
            // The row truncates subtitles; where the speech goes must stay whole.
            <span className="whitespace-normal">
              Applies from the next call.
              {route.data === undefined ? null : ` ${routeText(route.data)}`}
            </span>
          }
          control={
            <Select
              aria-label="Call language"
              className="w-48"
              value={preferences.call_language}
              options={languageOptions}
              isPending={change.isPending}
              onValueChange={(language) => {
                change.mutate({ setting: "call_language", language });
              }}
            />
          }
        />
      </SettingList>
      <SettingError message={change.isError ? failureMessage(change.error) : null} />
      <SettingError message={route.isError ? failureMessage(route.error) : null} />
    </div>
  );
}

export function CallLanguageSetting() {
  const preferences = usePreferences();
  return (
    <AsyncView
      state={filledState(preferences)}
      loadingLabel="Loading the call language"
      loading={<Skeleton className="h-12 w-full rounded-md" />}
    >
      {(value) => <CallLanguageRow preferences={value} />}
    </AsyncView>
  );
}
