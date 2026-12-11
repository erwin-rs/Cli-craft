const choices = document.querySelector('.choices');
const examples = [...choices.querySelectorAll('button')];
const formats = document.querySelector('.format');
const options = formats.querySelectorAll('button');
const bytes = document.querySelector('#bytes');
let active;

function showFormat(format) {
  const output = active.querySelector(`[data-format="${format}"]`);
  active.querySelectorAll('pre').forEach(pre => pre.hidden = pre !== output);
  active.querySelector('.command span').textContent = format;
  for (const button of options) {
    button.setAttribute('aria-pressed', button.textContent.toLowerCase() === format);
  }
  // The CLI terminates stdout with a newline, omitted in the HTML.
  bytes.textContent = new TextEncoder().encode(output.textContent + '\n').length + ' bytes';
}

function showExample(selected) {
  for (const button of examples) {
    const article = document.getElementById(button.getAttribute('aria-controls'));
    button.setAttribute('aria-pressed', button === selected);
    article.hidden = button !== selected;
    if (!article.hidden) active = article;
  }
  formats.querySelector('[role="group"]').hidden = active.querySelectorAll('pre').length === 1;
  showFormat(active.querySelector('.command span').textContent);
}

for (const button of examples) {
  button.addEventListener('click', () => showExample(button));
}
for (const button of options) {
  button.addEventListener('click', () => showFormat(button.textContent.toLowerCase()));
}
showExample(examples[0]);
choices.hidden = formats.hidden = false;

const statusMessage = document.querySelector('#status');
let timeout;
for (const button of document.querySelectorAll('.copy')) {
  button.hidden = false;
  button.addEventListener('click', async () => {
    const code = button.dataset.source
      ? document.getElementById(button.dataset.source)
      : active.querySelector('.command code');
    try {
      await navigator.clipboard.writeText(code.textContent);
      statusMessage.textContent = code.id === 'setup-prompt' ? 'Prompt copied' : 'Copied to clipboard';
    } catch {
      const range = document.createRange();
      range.selectNodeContents(code);
      window.getSelection().removeAllRanges();
      window.getSelection().addRange(range);
      statusMessage.textContent = 'Text selected. Use your device’s Copy command.';
    }
    clearTimeout(timeout);
    timeout = setTimeout(() => statusMessage.textContent = '', 2800);
  });
}

// Keep links to sections from the original site working.
const previousSections = {
  terminal: 'examples', simulador: 'examples', instalar: 'install',
  gates: 'rules', arquitectura: 'faq', facil: 'main', 'contenido-principal': 'main'
};
function followSection() {
  const id = location.hash.slice(1);
  const target = Object.hasOwn(previousSections, id) ? previousSections[id] : id;
  const example = examples.find(button => button.getAttribute('aria-controls') === target);
  if (example) showExample(example);
  if (example || target !== id) document.getElementById(example ? 'examples' : target).scrollIntoView();
}
window.addEventListener('hashchange', followSection);
followSection();
