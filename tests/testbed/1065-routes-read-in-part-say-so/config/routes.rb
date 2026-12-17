Rails.application.routes.draw do
  scope module: ENV["API"] do
    get "ping", to: "pings#show"
  end
end
