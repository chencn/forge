// Contributor License Agreement: checks that each commit author of a pull request has signed
// .github/CLA.md, and records a signature when an author comments with the signing sentence. The
// result is the commit status "CLA" on the head commit; the branch rules require it.
//
// Signatures are stored in signatures/cla.json on the `cla-signatures` branch of this repository.
// Run by the cla job of pull-requests.yml: for the pull request of its event, or, on a schedule or by
// hand, for every open pull request whose head commit has no "CLA" status yet, such as one opened
// while the check could not run.

module.exports = async ({ github, context, core }) => {
  const SENTENCE = "I have read the CLA Document and I hereby sign the CLA";
  const FILE = "signatures/cla.json";
  const BRANCH = "cla-signatures";
  // GitHub App accounts (names ending in [bot]) cannot sign; the person who opens the
  // pull request signs and is responsible for commits made by the tools they use.
  const ALLOWED = new Set(["chenyme"]);
  const MARKER = "<!-- cla-check -->";
  const { owner, repo } = context.repo;
  const documentUrl = `https://github.com/${owner}/${repo}/blob/HEAD/.github/CLA.md`;
  // Scheduled runs may carry no repository in their payload.
  const repoId = context.payload.repository?.id
    ?? (await github.rest.repos.get({ owner, repo })).data.id;

  // Checks pull request `number` and sets the "CLA" status of its head commit.
  const check = async (number) => {
    const pr = (await github.rest.pulls.get({ owner, repo, pull_number: number })).data;
    const commits = await github.paginate(github.rest.pulls.listCommits,
      { owner, repo, pull_number: number, per_page: 100 });
    const authors = new Map();
    const unlinked = new Set();
    for (const commit of commits) {
      const user = commit.author;
      if (!user) unlinked.add(commit.commit.author.name);
      else if (user.type !== "Bot" && !user.login.endsWith("[bot]")
        && !ALLOWED.has(user.login.toLowerCase())) authors.set(user.id, user.login);
    }

    const read = async () => {
      try {
        const { data } = await github.rest.repos.getContent(
          { owner, repo, path: FILE, ref: BRANCH });
        const signatures = JSON.parse(Buffer.from(data.content, "base64").toString("utf8"));
        return { signatures, sha: data.sha };
      } catch (error) {
        if (error.status !== 404) throw error;
        return { signatures: { signedContributors: [] }, sha: undefined };
      }
    };
    let { signatures, sha } = await read();
    let signed = new Set(signatures.signedContributors.map((entry) => entry.id));

    // A signature is a line that is exactly the sentence, outside quoted (">") lines, so a
    // reply that quotes the request and adds the sentence also counts.
    const signs = (body) => body.split(/\r?\n/)
      .filter((line) => !/^\s*>/.test(line))
      .some((line) => line.trim().toLowerCase() === SENTENCE.toLowerCase());
    const comments = await github.paginate(github.rest.issues.listComments,
      { owner, repo, issue_number: number, per_page: 100 });
    const signing = new Map();
    for (const item of comments) {
      const id = item.user.id;
      if (item.user.type !== "Bot" && authors.has(id) && !signing.has(id) && signs(item.body)) {
        signing.set(id, item);
      }
    }

    // The file is written with the SHA it was read at. When another run wrote it in
    // between, GitHub answers 409 (422 if the file was created meanwhile): read it again.
    const ATTEMPTS = 4;
    for (let attempt = 1; ; attempt++) {
      const pending = [...signing.values()].filter((item) => !signed.has(item.user.id));
      if (!pending.length) break;
      for (const item of pending) {
        signatures.signedContributors.push({
          name: item.user.login, id: item.user.id, comment_id: item.id,
          created_at: item.created_at, repoId, pullRequestNo: number,
        });
      }
      const names = pending.map((item) => item.user.login).join(", ");
      try {
        await github.rest.repos.createOrUpdateFileContents({
          owner, repo, path: FILE, branch: BRANCH, sha,
          message: `chore: record the CLA signature of ${names}`,
          content: Buffer.from(`${JSON.stringify(signatures, null, 2)}\n`).toString("base64"),
        });
      } catch (error) {
        if (![409, 422].includes(error.status) || attempt === ATTEMPTS) throw error;
        core.info(`The signature file changed while recording ${names}; reading it again.`);
        ({ signatures, sha } = await read());
        signed = new Set(signatures.signedContributors.map((entry) => entry.id));
        continue;
      }
      for (const item of pending) signed.add(item.user.id);
      core.info(`Recorded the signature of ${names}.`);
      break;
    }

    const missing = [...authors].filter(([id]) => !signed.has(id)).map(([, login]) => login);
    const passed = missing.length === 0 && unlinked.size === 0;
    const waiting = [...missing, ...unlinked].join(", ");
    await github.rest.repos.createCommitStatus({
      owner, repo, sha: pr.head.sha, context: "CLA", target_url: documentUrl,
      state: passed ? "success" : "failure",
      description: (passed ? "All commit authors have signed the CLA" : `Waiting for ${waiting}`).slice(0, 140),
    });

    const previous = comments.find((item) => item.user.type === "Bot" && item.body.includes(MARKER));
    let body;
    if (passed) {
      if (!previous) return;
      body = `${MARKER}\nAll commit authors have signed the [Contributor License Agreement](${documentUrl}). Thank you!`;
    } else {
      const lines = [
        MARKER,
        `Thank you for your contribution. Before it can be merged, every commit author signs the [Contributor License Agreement](${documentUrl}) once.`,
      ];
      if (missing.length) {
        lines.push("", `Still to sign: ${missing.map((login) => `@${login}`).join(", ")}. Post a comment on this pull request with this line:`,
          "", "```", SENTENCE, "```");
      }
      if (unlinked.size) {
        lines.push("", `Some commits are authored with an email address that is not linked to a GitHub account (${[...unlinked].join(", ")}). Add the address to your account under Settings → Emails, or amend the commits, then comment \`recheck\`.`);
      }
      lines.push("", "Comment `recheck` to run this check again.");
      body = lines.join("\n");
    }
    if (previous?.body === body) return;
    if (previous) await github.rest.issues.updateComment({ owner, repo, comment_id: previous.id, body });
    else await github.rest.issues.createComment({ owner, repo, issue_number: number, body });
  };

  const number = context.payload.pull_request?.number ?? context.payload.issue?.number;
  if (number) {
    await check(number);
    return;
  }
  const pulls = await github.paginate(github.rest.pulls.list,
    { owner, repo, state: "open", per_page: 100 });
  for (const pr of pulls) {
    const { data } = await github.rest.repos.getCombinedStatusForRef(
      { owner, repo, ref: pr.head.sha, per_page: 100 });
    if (data.statuses.some((status) => status.context === "CLA")) continue;
    core.info(`#${pr.number}: no CLA status on ${pr.head.sha}; checking.`);
    await check(pr.number);
  }
};
