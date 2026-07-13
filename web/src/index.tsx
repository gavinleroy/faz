/* @refresh reload */
import { render } from "solid-js/web";

import App from "./App";
import { connect } from "./store";
import "./style.css";

connect();
render(() => <App />, document.getElementById("root")!);
