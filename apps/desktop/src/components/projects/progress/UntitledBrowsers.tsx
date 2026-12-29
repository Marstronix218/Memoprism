import { useState } from "react";
import { api } from "../../../lib/api";
import { listed } from "../../../lib/progressFormat";
import { errorMessage } from "../../ui";

/** Browsers whose window titles aren't kept, so their time matches no project, and where to look. */
export function UntitledBrowsers({ browsers }: { browsers: string[] }) {
  const [error, setError] = useState("");
  if (!browsers.length) return null;
  const open = () => {
    setError("");
    api.openAutomationSettings().catch((cause) => setError(`Couldn't open System Settings: ${errorMessage(cause)}`));
  };
  return (
    <>
      Most recent {listed(browsers)} windows have no title, so that time may not be matched to a project. In System Settings, check that Memoprism is allowed to control {browsers.length > 1 ? "these browsers" : browsers[0]}.{" "}
      <button type="button" className="now-link" onClick={open}>Open Automation settings</button>
      {error && <span role="alert"> {error}</span>}
    </>
  );
}
