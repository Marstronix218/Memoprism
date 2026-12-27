import { Brain, ChevronRight } from "lucide-react";
import type { ReactNode } from "react";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/dialog";
import { EmptyState as AffectEmptyState } from "@/components/ui/empty-state";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Spinner } from "@/components/ui/spinner";
import { Switch } from "@/components/ui/switch";
import type { RangeKey } from "../types";

export { errorMessage } from "../lib/errors";

export function PageHeader({
  eyebrow,
  title,
  description,
  actions,
}: {
  eyebrow: string;
  title: string;
  description: string;
  actions?: ReactNode;
}) {
  return (
    <header className="page-header">
      <div>
        <div className="eyebrow">{eyebrow}</div>
        <h1>{title}</h1>
        <p>{description}</p>
      </div>
      {actions && <div className="header-actions">{actions}</div>}
    </header>
  );
}

export function PanelHeader({ title, subtitle, link }: { title: string; subtitle: string; link?: string }) {
  return (
    <div className="panel-header">
      <div><h2>{title}</h2><p>{subtitle}</p></div>
      {link && <a href={link}>View all <ChevronRight size={14} /></a>}
    </div>
  );
}

export function Segmented<T extends string>({
  options,
  value,
  onChange,
  label,
}: {
  options: { value: T; label: string; count?: number }[];
  value: T;
  onChange: (value: T) => void;
  label: string;
}) {
  return <SegmentedControl aria-label={label} size="sm" value={value} onChange={onChange} options={options} />;
}

export function RangePicker({ value, onChange }: { value: RangeKey; onChange: (range: RangeKey) => void }) {
  return (
    <Segmented
      label="Date range"
      value={value}
      onChange={onChange}
      options={[
        { value: "today", label: "Today" },
        { value: "7d", label: "7 days" },
        { value: "30d", label: "30 days" },
      ]}
    />
  );
}

export function Modal({
  title,
  onClose,
  children,
  wide = false,
}: {
  title: string;
  onClose: () => void;
  children: ReactNode;
  wide?: boolean;
}) {
  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose(); }} title={title} size={wide ? "lg" : "md"} closeLabel="Close dialog">
      {children}
    </Dialog>
  );
}

export function ResourceState<T>({
  data,
  error,
  loading,
  reload,
  children,
}: {
  data?: T;
  error?: string;
  loading: boolean;
  /** Offers Try again when the view couldn't load. */
  reload?: () => unknown;
  children: (data: T) => ReactNode;
}) {
  if (loading && !data) return <div className="loading-state"><Spinner size={16} /><span>Loading…</span></div>;
  if (error && !data) return <EmptyState title="Couldn’t load this" detail={error} action={reload && <Button variant="secondary" size="sm" onClick={() => void reload()}>Try again</Button>} />;
  return data ? children(data) : <EmptyState title="Nothing here yet" detail="Finish setup and Memoprism starts filling this in." />;
}

export function EmptyState({ title, detail, action, icon }: { title: string; detail: string; action?: ReactNode; icon?: ReactNode }) {
  return <AffectEmptyState title={title} text={detail} action={action} icon={icon ?? <Brain size={16} />} />;
}

export function Toggle({
  label,
  detail,
  checked,
  onChange,
  disabled = false,
}: {
  label: string;
  detail: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
}) {
  return <Switch className="toggle-row" label={label} description={detail} placement="end" checked={checked} disabled={disabled} onChange={(event) => onChange(event.target.checked)} />;
}

export function SettingsHeading({ icon, title, detail }: { icon: ReactNode; title: string; detail: string }) {
  return <div className="settings-heading"><div>{icon}</div><span><strong>{title}</strong><p>{detail}</p></span></div>;
}

export function Notice({ tone, children }: { tone: "ok" | "error" | "info"; children: ReactNode }) {
  return <p className={`notice ${tone}`} role={tone === "error" ? "alert" : "status"}>{children}</p>;
}

