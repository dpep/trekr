RSpec.describe "widgets" do
  before { routes.draw { get "show" => "anonymous#show" } }
end
