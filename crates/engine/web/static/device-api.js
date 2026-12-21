"use strict";

window.deviceApi = async (path, body) => {
  const options = {cache: "no-store", credentials: "same-origin"};
  if (body !== undefined) {
    options.method = "POST";
    options.headers = {"Content-Type": "application/json"};
    options.body = JSON.stringify(body);
  }
  const response = await fetch(path, options);
  const result = await response.json();
  if (response.status === 401 && location.pathname !== "/pair") location.replace("/pair");
  if (!response.ok) throw new Error(result.error ?? "connection");
  return result;
};
