import { Link } from "react-router";

export function NotFoundPage() {
  return (
    <main className="mx-auto flex min-h-dvh max-w-xl flex-col justify-center px-6">
      <h1 className="font-display text-[2.5rem] leading-tight font-[560] tracking-[-0.02em]">
        This page does not exist
      </h1>
      <p className="mt-3 text-muted">
        The site publishes only what is built, so a page about a plan may not be here yet.
      </p>
      <Link to="/" className="mt-6 text-accent underline underline-offset-4">
        Go to the overview
      </Link>
    </main>
  );
}
