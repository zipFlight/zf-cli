// SPDX-License-Identifier: AGPL-3.0-or-later
import { Component, type ReactNode } from "react";

/**
 * Keeps a failure in one part of the screen from blanking the whole window. Without it, an
 * error while drawing (a library that fails to load, a bug) leaves an empty window with the
 * reason visible only in the developer console.
 */
export default class ErrorBoundary extends Component<
  { what: string; children: ReactNode; onLeave?: () => void; leaveLabel?: string },
  { error: Error | null }
> {
  state = { error: null as Error | null };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  componentDidCatch(error: Error) {
    console.error(`${this.props.what} failed:`, error);
  }

  render() {
    const { error } = this.state;
    if (!error) return this.props.children;
    return (
      <div className="page" role="alert">
        <h2>{this.props.what} could not be shown</h2>
        <p className="error path">{error.message || String(error)}</p>
        <div className="row">
          {this.props.onLeave && (
            <button className="primary" onClick={() => { this.props.onLeave!(); this.setState({ error: null }); }}>
              {this.props.leaveLabel ?? "Go back"}
            </button>
          )}
          <button onClick={() => this.setState({ error: null })}>Try again</button>
        </div>
      </div>
    );
  }
}
