import type { ProjectRecord } from "../../types";

const TONES = ["accent", "mint", "rose", "slate"] as const;

/** The same project always gets the same tone; the id survives renames. */
function markTone(id: string): (typeof TONES)[number] {
  let hash = 0;
  for (const char of id) hash = (hash * 31 + char.codePointAt(0)!) >>> 0;
  return TONES[hash % TONES.length];
}

/** Up to two initials, from the first words that start with a letter or number. */
function monogram(name: string): string {
  const words = name.match(/[\p{L}\p{N}][\p{L}\p{N}\p{M}'’]*/gu) ?? [];
  const initials = words.slice(0, 2).map((word) => Array.from(word)[0]).join("");
  return (initials || Array.from(name.trim())[0] || "?").toLocaleUpperCase();
}

/** A project's monogram tile. Decorative: the name is always beside it. */
export function ProjectMark({ project, size = "md", provisional = false }: {
  project: Pick<ProjectRecord, "id" | "name">;
  size?: "md" | "lg";
  /** Not a project yet: outlined instead of filled, without a tone of its own. */
  provisional?: boolean;
}) {
  return (
    <span className={`project-mark is-${size} ${provisional ? "is-provisional" : `tone-${markTone(project.id)}`}`} aria-hidden="true">
      {monogram(project.name)}
    </span>
  );
}
