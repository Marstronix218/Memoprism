import { Eye } from "lucide-react";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/select-clean";
import { TextField } from "@/components/ui/text-field";
import { api } from "../lib/api";
import { clientDisplayLabel } from "../pages/AgentsPage";
import { useAppStatus } from "../state/AppStatus";
import type { AgentProfilePreview } from "../types";
import { AgentPayload } from "./AgentPayload";
import { errorMessage, Modal } from "./ui";

const REASONS: Record<string, string> = {
  sharing_paused: "sharing with AI apps is paused",
  revoked: "you revoked it",
  unknown_client: "you haven't approved it yet",
  first_connection: "you haven't approved it yet",
  identity_changed: "it now calls itself something else and needs your approval",
  denied_by_user: "you don't allow it to read facts about you",
  recently_denied: "you recently said no to this",
  not_granted: "you haven't let it read facts about you",
  ask_each_time: "it has to ask you each time",
};

/** Opens on what one connected app would get from the profile for a topic, through the same rules as a real request. */
export function ProfilePreviewButton() {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button size="sm" variant="secondary" icon={<Eye size={14} />} onClick={() => setOpen(true)}>See what an app gets</Button>
      {open && <ProfilePreviewDialog onClose={() => setOpen(false)} />}
    </>
  );
}

function ProfilePreviewDialog({ onClose }: { onClose: () => void }) {
  const { mcp } = useAppStatus();
  const clients = (mcp.data?.clients ?? []).filter((client) => client.status !== "revoked");
  const [picked, setPicked] = useState("");
  const [topic, setTopic] = useState("");
  const [preview, setPreview] = useState<AgentProfilePreview>();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const clientId = clients.some((client) => client.id === picked) ? picked : clients[0]?.id ?? "";
  const client = clients.find((entry) => entry.id === clientId);

  const run = async () => {
    setLoading(true);
    setError("");
    setPreview(undefined);
    try { setPreview(await api.previewAgentProfile(clientId, topic.trim() || undefined)); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setLoading(false); }
  };

  return (
    <Modal title="What an app gets about you" wide onClose={onClose}>
      {client ? (
        <>
          <form className="project-agent-preview-form" onSubmit={(event) => { event.preventDefault(); void run(); }}>
            <Select size="sm" label="AI app" options={clients.map((entry) => ({ value: entry.id, label: clientDisplayLabel(entry) }))} value={clientId} onChange={(value) => { setPicked(value); setPreview(undefined); }} />
            <TextField size="sm" label="Topic" optional maxLength={200} placeholder="Hotels for a trip to Tokyo" value={topic} onChange={(event) => { setTopic(event.target.value); setPreview(undefined); }} />
            <Button size="sm" type="submit" variant="primary" loading={loading} disabled={loading}>Preview</Button>
          </form>
          <p className="field-hint">With no topic, an app gets only the preferences and notes that fit any answer.</p>
          {error && <p className="error-message" role="alert">{error}</p>}
          {preview && (
            <div className="project-agent-preview-result">
              <p className="project-agent-preview-sent" role="status">Nothing was sent. This uses the same rules as a real request.</p>
              {preview.allowed
                ? <AgentPayload text={preview.text} rawLabel="Exact text the app would get" />
                : <p className="project-agent-preview-denied">{clientDisplayLabel(client)} would get nothing: {REASONS[preview.reason ?? ""] ?? "it isn't allowed to read facts about you"}. <a className="now-link" href="#/agents">Change it</a></p>}
            </div>
          )}
        </>
      ) : <p>No AI apps are connected. <a className="now-link" href="#/agents">Connect an AI app</a></p>}
      <div className="modal-actions"><Button variant="secondary" onClick={onClose}>Close</Button></div>
    </Modal>
  );
}
