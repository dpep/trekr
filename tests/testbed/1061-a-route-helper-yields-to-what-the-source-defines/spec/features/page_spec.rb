RSpec.describe "a page" do
  let(:login_path) { "/x" }

  include_examples "a page"
end

RSpec.describe "a form with its own path" do
  let(:invoices_path) { "/x" }

  include_examples "a form"
end

RSpec.describe "a form" do
  include_examples "a form"
end
