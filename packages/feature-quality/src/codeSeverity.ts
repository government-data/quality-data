/**
 * A proposed rule's code (decision 0117) with the severity chosen in the
 * form: its `severity:` line, the rule's own key at the rule's indent,
 * written with the chosen value. Code without that line is returned as it is.
 */
export function withSeverity(code: string, severity: string | undefined): string {
  if (!severity) return code;
  return code.replace(/^( {2}severity: )[a-z]+$/m, `$1${severity}`);
}
