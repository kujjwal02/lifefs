// The Fumadocs loader over the published collections. Server only: route loaders and the search
// index read it at build time. The browser loads page bodies through `collections/browser`.
import { loader } from "fumadocs-core/source";
import { engineering, generated, site } from "collections/server";

export const source = loader(
  {
    engineering: engineering.toFumadocsSource(),
    site: site.toFumadocsSource(),
    generated: generated.toFumadocsSource(),
  },
  { baseUrl: "/" },
);

export type DocPage = NonNullable<ReturnType<typeof source.getPage>>;
