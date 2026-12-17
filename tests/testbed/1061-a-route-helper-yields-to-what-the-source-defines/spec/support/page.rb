RSpec.shared_examples "a page" do
  it { visit login_path }
end

RSpec.shared_examples "a form" do
  it { visit invoices_path }
end
