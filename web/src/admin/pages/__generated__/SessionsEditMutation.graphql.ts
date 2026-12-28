/**
 * @generated SignedSource<<c94cffc120916263db8f572daecbfc5b>>
 * @lightSyntaxTransform
 */

/* tslint:disable */
/* eslint-disable */
// @ts-nocheck

import { ConcreteRequest } from 'relay-runtime';
export type SessionsEditMutation$variables = {
  config?: string | null | undefined;
  id: string;
  name: string;
};
export type SessionsEditMutation$data = {
  readonly updateSession: {
    readonly config: any;
    readonly id: string;
    readonly name: string;
  };
};
export type SessionsEditMutation = {
  response: SessionsEditMutation$data;
  variables: SessionsEditMutation$variables;
};

const node: ConcreteRequest = (function(){
var v0 = {
  "defaultValue": null,
  "kind": "LocalArgument",
  "name": "config"
},
v1 = {
  "defaultValue": null,
  "kind": "LocalArgument",
  "name": "id"
},
v2 = {
  "defaultValue": null,
  "kind": "LocalArgument",
  "name": "name"
},
v3 = [
  {
    "alias": null,
    "args": [
      {
        "kind": "Variable",
        "name": "config",
        "variableName": "config"
      },
      {
        "kind": "Variable",
        "name": "id",
        "variableName": "id"
      },
      {
        "kind": "Variable",
        "name": "name",
        "variableName": "name"
      }
    ],
    "concreteType": "Session",
    "kind": "LinkedField",
    "name": "updateSession",
    "plural": false,
    "selections": [
      {
        "alias": null,
        "args": null,
        "kind": "ScalarField",
        "name": "id",
        "storageKey": null
      },
      {
        "alias": null,
        "args": null,
        "kind": "ScalarField",
        "name": "name",
        "storageKey": null
      },
      {
        "alias": null,
        "args": null,
        "kind": "ScalarField",
        "name": "config",
        "storageKey": null
      }
    ],
    "storageKey": null
  }
];
return {
  "fragment": {
    "argumentDefinitions": [
      (v0/*:: as any*/),
      (v1/*:: as any*/),
      (v2/*:: as any*/)
    ],
    "kind": "Fragment",
    "metadata": null,
    "name": "SessionsEditMutation",
    "selections": (v3/*:: as any*/),
    "type": "MutationRoot",
    "abstractKey": null
  },
  "kind": "Request",
  "operation": {
    "argumentDefinitions": [
      (v1/*:: as any*/),
      (v2/*:: as any*/),
      (v0/*:: as any*/)
    ],
    "kind": "Operation",
    "name": "SessionsEditMutation",
    "selections": (v3/*:: as any*/)
  },
  "params": {
    "cacheID": "3d5c9803920d1fc368f3fb05f5a4989b",
    "id": null,
    "metadata": {},
    "name": "SessionsEditMutation",
    "operationKind": "mutation",
    "text": "mutation SessionsEditMutation(\n  $id: ID!\n  $name: String!\n  $config: String\n) {\n  updateSession(id: $id, name: $name, config: $config) {\n    id\n    name\n    config\n  }\n}\n"
  }
};
})();

(node as any).hash = "6203e0304ecfb33f279c2d3d49ad6859";

export default node;
