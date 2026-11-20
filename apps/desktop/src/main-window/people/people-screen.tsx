import { AsyncView, Input, Page, RowList } from "@lifefs/ui";
import { type ReactNode, type RefObject, useMemo, useRef, useState } from "react";
import { asyncState } from "../../server/queries";
import { usePeople } from "../client/queries";
import type { Person } from "../client/schema";
import { type AppCommand, useCommands } from "../commands";
import { NewPerson } from "./new-person";
import { PersonRow } from "./person-row";

/** People whose name holds the search text, in the server's order. */
function peopleNamed(people: readonly Person[], nameSearch: string): Person[] {
  const wanted = nameSearch.trim().toLowerCase();
  return people.filter((person) => person.name.toLowerCase().includes(wanted));
}

function PeopleList({
  people,
  nameSearch,
}: {
  readonly people: readonly Person[];
  readonly nameSearch: string;
}): ReactNode {
  const matches = peopleNamed(people, nameSearch);
  if (matches.length === 0) {
    return <p className="py-6 text-muted">No person has a name with "{nameSearch.trim()}".</p>;
  }
  return (
    <RowList label="People">
      {matches.map((person) => (
        <PersonRow key={person.id} person={person} />
      ))}
    </RowList>
  );
}

function focusField(field: RefObject<HTMLInputElement | null>) {
  field.current?.focus();
  field.current?.select();
}

function usePeopleCommands(
  nameInput: RefObject<HTMLInputElement | null>,
  searchInput: RefObject<HTMLInputElement | null>,
) {
  const commands = useMemo(
    (): AppCommand[] => [
      {
        id: "people.add",
        title: "Add person",
        group: "people",
        keywords: ["new", "create", "name"],
        commandKey: "n",
        run: () => {
          focusField(nameInput);
        },
      },
      {
        id: "people.search",
        title: "Search people",
        group: "people",
        keywords: ["find", "filter", "name"],
        commandKey: "f",
        run: () => {
          focusField(searchInput);
        },
      },
    ],
    [nameInput, searchInput],
  );
  useCommands(commands);
}

/** People: everyone lifefs can name in a meeting, and whose voice it remembers. */
export function PeopleScreen(): ReactNode {
  const people = usePeople();
  const [nameSearch, setNameSearch] = useState("");
  const nameInput = useRef<HTMLInputElement>(null);
  const searchInput = useRef<HTMLInputElement>(null);
  usePeopleCommands(nameInput, searchInput);
  return (
    <Page
      title="People"
      description="The people in your meetings. lifefs names an enrolled voice in new meetings."
    >
      <NewPerson nameInput={nameInput} />
      <div className="flex flex-col gap-3">
        <Input
          ref={searchInput}
          type="search"
          aria-label="Search people by name"
          placeholder="Search by name"
          value={nameSearch}
          onChange={(event) => {
            setNameSearch(event.target.value);
          }}
          className="max-w-field"
        />
        <AsyncView
          state={asyncState(people, (loaded) => loaded.length === 0)}
          loadingLabel="Loading people"
          empty={{
            title: "No people yet",
            children:
              "Add a person above, or assign a speaker in a meeting. Each person you name appears here.",
          }}
        >
          {(loaded) => <PeopleList people={loaded} nameSearch={nameSearch} />}
        </AsyncView>
      </div>
    </Page>
  );
}
