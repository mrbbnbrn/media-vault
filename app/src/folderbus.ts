// The library loaded its folder list (again): what else keeps folder or person
// names follows (the face boxes' list of people, the face scan's line).

export interface FolderName {
  id: number;
  name: string;
  person: boolean;
}

const subs = new Set<(folders: readonly FolderName[]) => void>();

export function onFoldersChanged(cb: (folders: readonly FolderName[]) => void): () => void {
  subs.add(cb);
  return () => void subs.delete(cb);
}

export function noteFolders(folders: readonly FolderName[]) {
  subs.forEach((f) => f(folders));
}
