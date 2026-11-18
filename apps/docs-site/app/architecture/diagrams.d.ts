declare module "virtual:architecture-diagrams" {
  /** SVG markup of each architecture view, keyed by view id. */
  export const diagramMarkup: Readonly<Record<string, string>>;
}
