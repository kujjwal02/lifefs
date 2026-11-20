// The language of this Mac's calls (decision 62). The job host reads it when a call's job starts
// and pins it for that call, so a change applies to the next call.
import { AsyncView, Select, type SelectOption, Skeleton } from "@lifefs/ui";
import type { CallLanguage, DesktopPreferences } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { asyncState } from "../server/queries";
import { useChangePreference, usePreferences } from "./preferences";
import { SettingError, SettingList, SettingRow } from "./rows";

/** Every value the setting takes, by name, with Several languages last: it is not a language. */
/** Returns `list`, and fails to compile when it misses a `CallLanguage`. */
function everyLanguage<const List extends readonly (readonly [CallLanguage, string])[]>(
  list: List & ([Exclude<CallLanguage, List[number][0]>] extends [never] ? unknown : never),
): List {
  return list;
}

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

/** Where the language is heard, as the job host routes it with the speech model installed. */
function routeHint(language: CallLanguage): string | undefined {
  switch (language) {
    case "hi":
      return "Sent to Deepgram";
    case "multi":
      return "Sent to Deepgram, for calls that switch language";
    case "mt":
      return "On this Mac only; Deepgram has no Maltese";
    case "bg":
    case "hr":
    case "cs":
    case "da":
    case "nl":
    case "en":
    case "et":
    case "fi":
    case "fr":
    case "de":
    case "el":
    case "hu":
    case "it":
    case "lv":
    case "lt":
    case "pl":
    case "pt":
    case "ro":
    case "sk":
    case "sl":
    case "es":
    case "sv":
    case "ru":
    case "uk":
      return undefined;
  }
}

const languageOptions: readonly SelectOption<CallLanguage>[] = languages.map(([language, name]) => {
  const hint = routeHint(language);
  return { value: language, label: name, ...(hint === undefined ? {} : { hint }) };
});

function CallLanguageRow({ preferences }: { readonly preferences: DesktopPreferences }) {
  const change = useChangePreference(preferences);
  return (
    <div className="flex flex-col gap-2">
      <SettingList label="Call language">
        <SettingRow
          title="Call language"
          subtitle={
            // The row truncates subtitles; this one is the route rule and must stay whole.
            <span className="whitespace-normal">
              Applies from the next call. Hindi and mixed calls go to Deepgram.
            </span>
          }
          control={
            <Select
              aria-label="Call language"
              className="w-48"
              value={preferences.call_language}
              options={languageOptions}
              disabled={change.isPending}
              onValueChange={(language) => {
                change.mutate({ setting: "call_language", language });
              }}
            />
          }
        />
      </SettingList>
      <SettingError message={change.isError ? failureMessage(change.error) : null} />
    </div>
  );
}

export function CallLanguageSetting() {
  const preferences = usePreferences();
  return (
    <AsyncView
      state={asyncState(preferences, () => false)}
      loadingLabel="Loading the call language"
      loading={<Skeleton className="h-12 w-full rounded-md" />}
      empty={{ title: "No settings" }}
    >
      {(value) => <CallLanguageRow preferences={value} />}
    </AsyncView>
  );
}
