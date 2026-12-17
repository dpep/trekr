Rails.application.routes.draw do
  Registry.names.each do |name|
    resources name, only: :index
  end
end
