#!/usr/bin/env node
import fs from "node:fs";
import { execFileSync } from "node:child_process";
import path from "node:path";

const registryPath = "docs/niagara-workbench/niagara-module-dependencies.json";
const registry = JSON.parse(fs.readFileSync(registryPath, "utf8"));
const errors = [];
const warnings = [];
const ids = new Set();
const nodes = new Map((registry.nodes ?? []).map((n) => [n.id, n]));
const edgeSet = new Set();
const moduleMap = new Map();

function attr(text, key) {
  const match = text.match(new RegExp(key + '="([^"]*)"'));
  return match ? match[1] : null;
}
function listEqual(a, b) {
  return JSON.stringify(a) === JSON.stringify(b);
}
function edgeKey(from, to) {
  return from + " -> " + to;
}
function requireText(value, label, moduleId) {
  if (typeof value !== "string" || value.trim() === "") errors.push(moduleId + ": missing " + label);
}
if (registry.schemaVersion !== 1) errors.push("Unsupported schemaVersion.");
if (!Array.isArray(registry.modules) || registry.modules.length === 0) errors.push("No modules registered.");
if (!Array.isArray(registry.nodes) || registry.nodes.length === 0) errors.push("No dependency nodes registered.");

for (const module of registry.modules ?? []) {
  const id = module.id;
  if (!id || ids.has(id)) errors.push("Missing or duplicate module id: " + id);
  ids.add(id);
  moduleMap.set(id, module);
  requireText(module.metadata?.runtimeProfile, "metadata.runtimeProfile", id);
  requireText(module.source?.kind, "source.kind", id);
  requireText(module.source?.note ?? module.source?.path, "source evidence", id);
  if (!Array.isArray(module.dependencies)) errors.push(id + ": dependencies must be an array.");
  const local = new Set();
  for (const dep of module.dependencies ?? []) {
    if (!dep.name) {
      errors.push(id + ": dependency without target name.");
      continue;
    }
    if (local.has(dep.name)) errors.push(id + ": duplicate dependency " + dep.name);
    local.add(dep.name);
    edgeSet.add(edgeKey(id, dep.name));
    if (!nodes.has(dep.name)) errors.push(id + ": target node missing from registry: " + dep.name);
    if (!dep.vendorVersion) errors.push(id + " -> " + dep.name + ": dependency vendorVersion missing.");
  }

  if (module.source?.kind === "raw_xml") {
    const sourcePath = module.source.path;
    if (!sourcePath || !fs.existsSync(sourcePath)) {
      errors.push(id + ": raw XML source missing: " + sourcePath);
      continue;
    }
    const xml = fs.readFileSync(sourcePath, "utf8");
    const root = xml.match(/<module\\b([^>]*)>/);
    if (!root) {
      errors.push(id + ": invalid raw XML module root.");
      continue;
    }
    const xmlId = attr(root[1], "name");
    const xmlProfile = attr(root[1], "runtimeProfile");
    if (xmlId !== id) errors.push(id + ": XML root module name mismatch (" + xmlId + ").");
    if (xmlProfile !== module.metadata.runtimeProfile) errors.push(id + ": XML runtimeProfile mismatch.");
    const depBlock = xml.match(/<dependencies>([\\s\\S]*?)<\\/dependencies>/);
    const xmlDeps = depBlock ? [...depBlock[1].matchAll(/<dependency\\b([^>]*)\\/?>/g)].map((m) => attr(m[1], "name")).filter(Boolean) : [];
    const registeredDeps = (module.dependencies ?? []).map((d) => d.name);
    if (!listEqual(xmlDeps, registeredDeps)) errors.push(id + ": registered dependency edges differ from raw XML. XML=[" + xmlDeps.join(",") + "] registry=[" + registeredDeps.join(",") + "]");
    const xmlParts = [...xml.matchAll(/<modulePart\\b([^>]*)\\/?>/g)].map((m) => ({name:attr(m[1],"name"),runtimeProfile:attr(m[1],"runtimeProfile")}));
    if (!listEqual(xmlParts, module.moduleParts ?? [])) errors.push(id + ": moduleParts differ from raw XML.");
    if (module.dependenciesComplete !== true) errors.push(id + ": raw XML dependencies must be marked complete.");
  } else if (module.source?.kind === "conversation_recovered") {
    requireText(module.source.timestamp, "source.timestamp", id);
    if (module.dependenciesComplete === true) warnings.push(id + ": complete edge list recovered from prior user-provided XML conversation; raw descriptor is not archived.");
    else warnings.push(id + ": dependency list is partial and must not be used as a complete graph.");
  } else if (module.source?.kind === "reference_summary") {
    requireText(module.source.path, "source.path", id);
    if (module.dependenciesComplete !== false) errors.push(id + ": reference-summary dependencies must remain incomplete.");
    warnings.push(id + ": reference-summary edges are partial; source XML descriptor is not yet normalized.");
  } else {
    errors.push(id + ": unsupported evidence kind " + module.source?.kind);
  }
}

for (const node of registry.nodes ?? []) {
  if (!node.id || !["registered", "referenced_only"].includes(node.descriptorStatus)) errors.push("Invalid node record: " + JSON.stringify(node));
  const shouldBeRegistered = moduleMap.has(node.id);
  if (shouldBeRegistered !== (node.descriptorStatus === "registered")) errors.push(node.id + ": descriptorStatus does not match module registry.");
}
for (const id of ids) if (!nodes.has(id)) errors.push("Module node missing: " + id);

const baseSha = process.env.BASE_SHA;
if (baseSha) {
  try {
    const baseText = execFileSync("git", ["show", baseSha + ":" + registryPath], {encoding:"utf8"});
    const base = JSON.parse(baseText);
    const currentModules = new Map((registry.modules ?? []).map((m) => [m.id, m]));
    const currentEdges = new Set();
    for (const m of registry.modules ?? []) for (const d of m.dependencies ?? []) currentEdges.add(edgeKey(m.id,d.name));
    const removals = new Set((registry.approvedEdgeRemovals ?? []).filter((r) => r.reason && r.adr).map((r) => edgeKey(r.from,r.to)));
    for (const old of base.modules ?? []) {
      if (!currentModules.has(old.id) && !(registry.approvedModuleRemovals ?? []).some((r) => r.id === old.id && r.reason && r.adr)) {
        errors.push("Module removal requires approvedModuleRemovals entry with ADR and reason: " + old.id);
      }
      for (const dep of old.dependencies ?? []) {
        const key = edgeKey(old.id,dep.name);
        if (!currentEdges.has(key) && !removals.has(key)) errors.push("Dependency edge removal is blocked without approvedEdgeRemovals entry: " + key);
      }
    }
  } catch (error) {
    errors.push("Could not compare registry with base commit " + baseSha + ": " + error.message);
  }
}

const edgeCount = edgeSet.size;
const complete = (registry.modules ?? []).filter((m) => m.dependenciesComplete === true).length;
const partial = (registry.modules ?? []).filter((m) => m.dependenciesComplete === false).length;
console.log("Niagara dependency registry: " + (registry.modules ?? []).length + " module descriptors; " + edgeCount + " directed edges; " + (registry.nodes ?? []).length + " nodes.");
console.log("Evidence coverage: " + complete + " complete lists, " + partial + " partial lists.");
for (const warning of warnings) console.warn("WARNING: " + warning);
if (errors.length) {
  for (const error of errors) console.error("ERROR: " + error);
  process.exit(1);
}
console.log("Niagara dependency registry gate: PASS");
