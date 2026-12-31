import { Import } from "lucide-react";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { useWithdrawn } from "../../hooks/useWithdrawn";
import { projectHref } from "../../lib/routes";
import type { ProjectResourceRecord, TaskList } from "../../types";
import { ProjectImportDialog } from "./ProjectImportDialog";
import "./project-tabs.css";

/** About's one-time import: choose lines or tasks, keep a copy on this Mac. */
export function ProjectImportSection({ projectId, onImported }: { projectId: string; onImported: () => void }) {
  const [importing, setImporting] = useState(false);
  const [saved, setSaved] = useState<{ text: string; tasks: boolean }>();
  // What the notice names may be what was just removed.
  useWithdrawn(() => setSaved(undefined));
  const finish = (text: string, tasks: boolean) => {
    setImporting(false);
    setSaved({ text, tasks });
    onImported();
  };
  const afterSource = (resource: ProjectResourceRecord) => finish(`Imported “${resource.label}” privately. It's listed under Knowledge and resources.`, false);
  const afterTasks = (list: TaskList) => {
    const count = list.tasks.filter((task) => task.inLatest).length;
    finish(`Imported ${count} ${count === 1 ? "task" : "tasks"} from “${list.source}” privately.`, true);
  };
  return (
    <section className="about-tab-part" aria-labelledby="project-import-title">
      <div className="about-tab-part-head">
        <span className="about-part-icon is-local" aria-hidden="true"><Import size={20} /></span>
        <div>
          <h2 id="project-import-title">One-time import</h2>
          <p>
            Bring in an email, document or task list and keep only the lines or tasks you choose. Memoprism saves a copy on this
            Mac. It doesn't connect to or sync with the source, and never changes the original. To attach something without
            reviewing it, use Add under Knowledge and resources.
          </p>
        </div>
        <Button variant="secondary" size="sm" onClick={() => { setSaved(undefined); setImporting(true); }}>Import a copy</Button>
      </div>
      {saved && <p className="refresh-status" role="status">{saved.text}{saved.tasks && <> <a className="now-link" href={projectHref(projectId)}>See the list in Overview</a></>}</p>}
      {importing && <ProjectImportDialog projectId={projectId} onSaved={afterSource} onTasksSaved={afterTasks} onClose={() => setImporting(false)} />}
    </section>
  );
}
