import {useTranslation} from "react-i18next";

export function AiExcludedFilesNotice({files}: {files: string[]}) {
    const {t} = useTranslation("ai");
    if (files.length === 0) return null;
    return <div className="ai-context-preview__exclusions" role="note">
        <details className="ai-context-preview__files">
            <summary>{t("context.excludedFiles", {count: files.length})}</summary>
            <ul>{files.map(file => <li key={file}>{file}</li>)}</ul>
        </details>
        <p>{t("context.excludedScope")}</p>
    </div>;
}
