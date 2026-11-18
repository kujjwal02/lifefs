// Prerendered to 404.html, which Workers serves for any path without a file.
import { NotFoundPage } from "@/components/not-found-page";

export function meta() {
  return [{ title: "Page not found · lifefs docs" }];
}

export default function NotFound() {
  return <NotFoundPage />;
}
