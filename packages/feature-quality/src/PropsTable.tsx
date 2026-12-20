import { type Component, type JSX } from "solid-js";

/**
 * A properties panel's table: one row per property, its name muted in the
 * first column and its value (with the row's own action) in the second.
 */
export const PropsTable: Component<{ label: string; children: JSX.Element }> = (props) => (
  <table class="table qd-table qd-props-table" aria-label={props.label}>
    <tbody>{props.children}</tbody>
  </table>
);

/** One row of a properties table: its name (or, given, `label` in its place) and value. */
export const Prop: Component<{ name: string; label?: JSX.Element; children: JSX.Element }> = (
  props,
) => (
  <tr>
    <th scope="row">{props.label ?? props.name}</th>
    <td>{props.children}</td>
  </tr>
);
