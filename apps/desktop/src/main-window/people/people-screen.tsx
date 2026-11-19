import { AsyncView, Input } from "@lifefs/ui";
import { type ReactNode, useState } from "react";
import { asyncState } from "../../server/queries";
import { usePeople } from "../client/queries";
import type { Person } from "../client/schema";
import { NewPerson } from "./new-person";
import { PersonRow } from "./person-row";

/** People whose name holds the search text, in the server's order. */
export function peopleNamed(people: readonly Person[], nameSearch: string): Person[] {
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
    <ul
      aria-label="People"
      className="flex flex-col divide-y divide-line rounded-md border border-line bg-surface"
    >
      {matches.map((person) => (
        <PersonRow key={person.id} person={person} />
      ))}
    </ul>
  );
}

/** People: everyone lifefs can name in a meeting, and whose voice it remembers. */
export function PeopleScreen(): ReactNode {
  const people = usePeople();
  const [nameSearch, setNameSearch] = useState("");
  return (
    <div className="h-full overflow-y-auto px-6 py-5">
      <div className="flex max-w-[720px] flex-col gap-5">
        <div className="flex flex-col gap-0.5">
          <h1 className="text-heading font-semibold">People</h1>
          <p className="text-muted">
            The people in your meetings. lifefs names an enrolled voice in new meetings.
          </p>
        </div>
        <NewPerson />
        <div className="flex flex-col gap-3">
          <Input
            type="search"
            aria-label="Search people by name"
            placeholder="Search by name"
            value={nameSearch}
            onChange={(event) => {
              setNameSearch(event.target.value);
            }}
            className="max-w-[320px]"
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
      </div>
    </div>
  );
}
